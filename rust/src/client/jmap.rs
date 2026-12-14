//! # JMAP
//!
//! The [`Jmap`] backend (RFC 8620): the session fetch and its cache, the
//! auth header, the resume loops and the paging every domain shares.
//!
//! One session serves contacts (RFC 9610), mail (RFC 8621) and calendars
//! (draft-ietf-jmap-calendars), whose verbs each domain adds in its own
//! jmap file.

use core::{
    error::Error as StdError,
    future::Future,
    hash::{Hash, Hasher},
};

use std::{
    collections::BTreeMap,
    pin::pin,
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use io_free::io::Io;
use io_http::{coroutine::Http, rfc9110::send::HTTP_DEFAULT_MAX_BODY_LEN};
use io_jmap::{
    calendars::JMAP_CALENDARS_CAPABILITY,
    rfc8620::{
        blob_download::jmap_blob_download, changes::*, error::JmapMethodError,
        session::JmapSession, session_get::jmap_session_get,
    },
    rfc8621::{JMAP_MAIL_CAPABILITY, email_submission::JMAP_SUBMISSION_CAPABILITY},
    rfc9610::{JMAP_CONTACTS_CAPABILITY, contact_card::changes::*},
};
use secrecy::{ExposeSecret, SecretString};
use serde::Serialize;
use serde_json::to_string;
use sha2::{Digest, Sha256};
use siphasher::sip::SipHasher13;
use url::Url;

use crate::{
    client::{
        Auth, Client, Host,
        http::{HttpKey, HttpRedirectRule, HttpWay},
        trust::CrossOrigin,
    },
    error::{BridgeError, coroutine_error},
    mail::listing::JMAP_PAGE,
};

/// The vocabulary token of every JMAP coroutine.
pub const IO: Io<Http> = Io::new();

/// A JMAP account reached through its session resource.
pub struct Jmap<'c, H> {
    pub client: &'c mut Client<H>,
    pub session_url: Url,
    pub auth: Auth<'c>,
}

/// The session fetch and the JMAP coroutine runners.
impl<H: Host> Jmap<'_, H> {
    /// Fetches the session resource afresh, caching it.
    ///
    /// A credential that cannot sign in then fails where the connection is
    /// opened rather than on whichever verb happens to run first.
    pub fn check_session(&mut self) -> Result<(), BridgeError> {
        self.fetch_session().map(|_| ())
    }

    /// The capability URNs served, from a fresh fetch.
    ///
    /// What the connection flow picks the domains to connect by
    /// ([`served_capabilities`]).
    pub fn capabilities(&mut self) -> Result<Vec<&'static str>, BridgeError> {
        let session = self.fetch_session()?;
        Ok(served_capabilities(&session))
    }

    /// The session resource (RFC 8620 §2), cached ([`SessionCache`]).
    pub fn session(&mut self) -> Result<JmapSession, BridgeError> {
        let key = session_key(&self.session_url, &self.auth.authorization()?);
        let cached = sessions().get(&key, Instant::now());
        match cached {
            Some(session) => Ok(session),
            None => self.fetch_session(),
        }
    }

    /// Fetches and caches the session resource, following redirects on
    /// its origin ([`Redirects`](crate::client::trust::Redirects)).
    ///
    /// A bare origin triggers /.well-known/jmap discovery.
    fn fetch_session(&mut self) -> Result<JmapSession, BridgeError> {
        let http_auth = self.auth.authorization()?;
        let session_url = self.session_url.clone();
        let coroutine = pin!(jmap_session_get(IO, &http_auth, &session_url));
        let session = self
            .client
            .http(HttpWay::request(), coroutine)?
            .map_err(|err| coroutine_error(&err))?;

        let key = session_key(&session_url, &http_auth);
        sessions().put(key, Instant::now(), session.clone());
        Ok(session)
    }

    /// Runs a JMAP method coroutine against the session's API URL.
    ///
    /// A failure drops the sessions cached for that API, so the next verb
    /// reads the session again rather than trusting a stale one.
    pub fn run<T, E>(
        &mut self,
        api_url: &Url,
        coroutine: impl Future<Output = Result<T, E>>,
    ) -> Result<T, BridgeError>
    where
        E: StdError + 'static,
    {
        self.try_run(api_url, coroutine)?.map_err(|err| {
            sessions().forget(api_url);
            coroutine_error(&err)
        })
    }

    /// Runs one `ContactCard/changes` round, an uncomputable state [`None`].
    ///
    /// [`Self::run`] would erase the error variant the fallback needs.
    pub fn run_changes(
        &mut self,
        api_url: &Url,
        coroutine: impl Future<Output = Result<JmapChangesOutput, JmapContactCardChangesError>>,
    ) -> Result<Option<JmapChangesOutput>, BridgeError> {
        let changes = changes_outcome(self.try_run(api_url, coroutine)?);
        if changes.is_err() {
            sessions().forget(api_url);
        }
        changes
    }

    /// Runs a JMAP coroutine, keeping its own result inside.
    ///
    /// The outer error is the transport's, for the runners above to read
    /// the coroutine's as it completed.
    pub fn try_run<T, E>(
        &mut self,
        api_url: &Url,
        coroutine: impl Future<Output = Result<T, E>>,
    ) -> Result<Result<T, E>, BridgeError>
    where
        E: StdError + 'static,
    {
        let coroutine = pin!(coroutine);
        self.client
            .http(HttpWay::fixed(api_url.as_str()), coroutine)
    }

    /// A blob from `url`, its redirects decided by [`Redirects`]: to
    /// another origin (a CDN) without the credential, never off https.
    ///
    /// io-jmap asks the bridge about each redirect, so every hop is a
    /// request of the coroutine on its own URL's stream.
    ///
    /// [`Redirects`]: crate::client::trust::Redirects
    pub fn download(&mut self, url: &Url, auth: &SecretString) -> Result<Vec<u8>, BridgeError> {
        let way = HttpWay {
            key: HttpKey::Request,
            throttled: true,
            redirect: HttpRedirectRule::Trust(CrossOrigin::Anonymous),
        };
        let download = pin!(jmap_blob_download(IO, auth, url, HTTP_DEFAULT_MAX_BODY_LEN));
        self.client
            .http(way, download)?
            .map_err(|err| coroutine_error(&err))
    }
}

/// How long a cached session resource is trusted.
///
/// io-jmap's outputs do not surface the `sessionState` saying it changed,
/// so the cache is bounded by age, by any call failing on it, and by every
/// mail session opening afresh.
const SESSION_TTL: Duration = Duration::from_secs(15 * 60);

/// The session resources fetched so far, by session URL and credential.
///
/// One fetch serves every verb of a pass, of every domain it covers.
pub struct SessionCache {
    entries: BTreeMap<String, (Instant, JmapSession)>,
}

impl SessionCache {
    /// The session cached under `key`, unless older than [`SESSION_TTL`].
    fn get(&mut self, key: &str, now: Instant) -> Option<JmapSession> {
        let (at, session) = self.entries.get(key)?;
        if now.duration_since(*at) < SESSION_TTL {
            return Some(session.clone());
        }
        self.entries.remove(key);
        None
    }

    /// Caches one session, dropping those past [`SESSION_TTL`].
    ///
    /// A refreshed token is a new key: the old one would stay for good.
    fn put(&mut self, key: String, now: Instant, session: JmapSession) {
        self.entries
            .retain(|_, (at, _)| now.duration_since(*at) < SESSION_TTL);
        self.entries.insert(key, (now, session));
    }

    /// Drops every session reached through `api_url`.
    pub fn forget(&mut self, api_url: &Url) {
        self.entries
            .retain(|_, (_, session)| session.api_url != *api_url);
    }
}

/// The process's session cache.
pub fn sessions() -> MutexGuard<'static, SessionCache> {
    static SESSIONS: Mutex<SessionCache> = Mutex::new(SessionCache {
        entries: BTreeMap::new(),
    });
    SESSIONS.lock().unwrap_or_else(|err| err.into_inner())
}

/// The cache key of a session: its URL and a digest of the credential.
///
/// A refreshed token or another login never reads another's session.
fn session_key(session_url: &Url, auth: &SecretString) -> String {
    let digest = Sha256::digest(auth.expose_secret().as_bytes());
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{session_url} {hex}")
}

/// The requests of one JMAP verb, all over the session it started with.
pub struct JmapCalls<'j, 'c, H> {
    pub jmap: &'j mut Jmap<'c, H>,
    pub session: JmapSession,
    pub auth: SecretString,
}

impl<'c, H: Host> Jmap<'c, H> {
    /// The verb's calls over the session, cached or fetched, read once.
    pub fn calls(&mut self) -> Result<JmapCalls<'_, 'c, H>, BridgeError> {
        let auth = self.auth.authorization()?;
        let session = self.session()?;
        Ok(JmapCalls {
            jmap: self,
            session,
            auth,
        })
    }
}

/// Reads a query a page at a time, answering it and whether it is whole.
///
/// `page` answers a page's objects, the stated total and its position. An
/// empty or non-advancing page short of the total is a capped listing: it
/// ends incomplete, so nothing left out reads as removed.
pub fn paged<T>(
    mut page: impl FnMut(u64) -> Result<(Vec<T>, Option<u64>, u64), BridgeError>,
) -> Result<(Vec<T>, bool), BridgeError> {
    let mut read = Vec::new();
    let mut position = 0;

    loop {
        let (objects, total, at) = page(position)?;
        let count = objects.len() as u64;
        read.extend(objects);
        let reached = at + count;
        if total.is_some_and(|total| reached >= total) {
            return Ok((read, true));
        }
        if count == 0 || reached <= position {
            return Ok((read, total.is_none() && count == 0));
        }
        position = reached;
    }
}

/// A failure no later pass changes, answered refused
/// ([`BridgeError::refusal`]).
pub fn refused(message: impl Into<String>) -> BridgeError {
    BridgeError::refusal(message)
}

/// The capabilities this app reads that have a primary account.
///
/// Submission rides the mail account, which `EmailSubmission/set` names.
fn served_capabilities(session: &JmapSession) -> Vec<&'static str> {
    [
        (JMAP_MAIL_CAPABILITY, JMAP_MAIL_CAPABILITY),
        (JMAP_SUBMISSION_CAPABILITY, JMAP_MAIL_CAPABILITY),
        (JMAP_CONTACTS_CAPABILITY, JMAP_CONTACTS_CAPABILITY),
        (JMAP_CALENDARS_CAPABILITY, JMAP_CALENDARS_CAPABILITY),
    ]
    .into_iter()
    .filter(|(urn, account)| {
        session.capabilities.contains_key(*urn)
            && !session.primary_account_id_for(account).is_empty()
    })
    .map(|(urn, _)| urn)
    .collect()
}

/// The server's `maxObjectsInGet` (RFC 8620 §2), else [`JMAP_PAGE`].
pub fn max_objects_in_get(session: &JmapSession) -> u64 {
    session
        .core_capability()
        .max_objects_in_get
        .filter(|max| *max > 0)
        .unwrap_or(JMAP_PAGE)
}

/// One page of a listing: [`JMAP_PAGE`], capped by `maxObjectsInGet`.
pub fn page_size(session: &JmapSession) -> u64 {
    JMAP_PAGE.min(max_objects_in_get(session))
}

/// Revision token of a ContactCard or a CalendarEvent: a hash of its JSON.
///
/// serde_json maps are key-sorted, so the hash ignores the server's order.
/// SipHash-1-3 with zero keys, the values `DefaultHasher` gave, is pinned:
/// a toolchain changing it would turn every staged `If-Match` stale.
pub fn etag(object: &impl Serialize) -> Option<String> {
    let json = to_string(object).ok()?;
    let mut hasher = SipHasher13::new();
    json.hash(&mut hasher);

    Some(format!("{:016x}", hasher.finish()))
}

/// A JMAP collection's id behind its account id, bare when none serves it.
///
/// Ids are unique per JMAP account only and the app keys a collection by
/// URL: unscoped, two accounts' same-named books would merge into one row.
/// [`crate::account::jmap_collection_id`] strips the prefix back off.
pub fn jmap_collection_path(session: &JmapSession, capability: &str, id: &str) -> String {
    match session.primary_accounts.get(capability) {
        Some(account) if !account.is_empty() => format!("{account}/{id}"),
        _ => id.to_string(),
    }
}

/// What a `ContactCard/changes` answered: its page of changes; [`None`]
/// when the server can no longer compute changes from the state asked
/// (`cannotCalculateChanges`), so the caller lists in full; any other
/// failure as it crosses.
pub fn changes_outcome(
    out: Result<JmapChangesOutput, JmapContactCardChangesError>,
) -> Result<Option<JmapChangesOutput>, BridgeError> {
    match out {
        Ok(out) => Ok(Some(out)),
        Err(JmapContactCardChangesError::Changes(JmapChangesError::Method(
            JmapMethodError::CannotCalculateChanges { .. },
        ))) => Ok(None),
        Err(err) => Err(coroutine_error(&err)),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use serde_json::{Value, from_value, json};

    use crate::client::jmap::*;

    /// A state the server can no longer compute changes from answers no
    /// changes, so the round starts over in full; any other method error
    /// fails with its status.
    #[test]
    fn a_state_the_server_cannot_compute_from_is_no_changes() {
        let method = |error: JmapMethodError| {
            JmapContactCardChangesError::Changes(JmapChangesError::Method(error))
        };

        let expired = method(JmapMethodError::CannotCalculateChanges { description: None });
        assert!(changes_outcome(Err(expired)).unwrap().is_none());

        let out = JmapChangesOutput {
            new_state: "s2".into(),
            has_more_changes: false,
            created: vec!["k1".into()],
            updated: Vec::new(),
            destroyed: Vec::new(),
        };
        let read = changes_outcome(Ok(out)).unwrap().unwrap();
        assert_eq!(read.created, ["k1"]);

        let refused = method(JmapMethodError::Forbidden { description: None });
        assert!(changes_outcome(Err(refused)).is_err());
    }

    /// A session whose `capabilities` and `primaryAccounts` are as given.
    fn jmap_session(capabilities: Value, primary: Value) -> JmapSession {
        from_value(json!({
            "username": "jane@example.com",
            "accounts": {},
            "primaryAccounts": primary,
            "capabilities": capabilities,
            "apiUrl": "https://api.example.com/jmap/",
            "downloadUrl": "",
            "uploadUrl": "",
            "eventSourceUrl": "",
            "state": "s1",
        }))
        .unwrap()
    }

    /// Pages of `size` objects out of `held`, the total stated or not, the
    /// position served as asked or stuck at `stuck`: what the listing
    /// answers and the positions asked, in order.
    fn pages(
        held: u64,
        size: u64,
        stated: bool,
        stuck: Option<u64>,
    ) -> ((Vec<u64>, bool), Vec<u64>) {
        let mut asked = Vec::new();
        let read = paged(|position| {
            asked.push(position);
            let at = stuck.unwrap_or(position);
            let objects = (at..held.min(at + size)).collect();
            Ok((objects, stated.then_some(held), at))
        });
        (read.unwrap(), asked)
    }

    /// A listing larger than a page is read a page at a time, by position,
    /// up to the stated total, and is whole.
    #[test]
    fn a_listing_larger_than_a_page_is_read_page_by_page() {
        let (read, asked) = pages(5, 2, true, None);

        assert_eq!(read, ((0..5).collect(), true));
        assert_eq!(asked, [0, 2, 4]);
    }

    /// An empty page short of the stated total ends the listing
    /// incomplete, so nothing left out reads as removed.
    #[test]
    fn a_listing_cut_short_of_its_total_is_never_complete() {
        let mut asked = Vec::new();
        let read = paged(|position| {
            asked.push(position);
            let objects = match position {
                0 => vec![1, 2],
                _ => Vec::new(),
            };
            Ok((objects, Some(5), position))
        });

        assert_eq!(read.unwrap(), (vec![1, 2], false));
        assert_eq!(asked, [0, 2]);
    }

    /// With no total stated, pages are read until an empty one, which
    /// ends the listing whole.
    #[test]
    fn a_server_stating_no_total_is_read_until_an_empty_page() {
        let (read, asked) = pages(5, 2, false, None);

        assert_eq!(read, ((0..5).collect(), true));
        assert_eq!(asked, [0, 2, 4, 5]);
    }

    /// A page that does not advance the position ends the listing
    /// incomplete rather than asking it again forever.
    #[test]
    fn a_server_ignoring_the_position_ends_the_listing_incomplete() {
        let (read, asked) = pages(5, 2, true, Some(0));

        assert_eq!(read, (vec![0, 1, 0, 1], false));
        assert_eq!(asked, [0, 2]);
    }

    /// A page failing fails the listing with its error.
    #[test]
    fn a_page_failing_fails_the_listing() {
        let read = paged::<u64>(|position| match position {
            0 => Ok((vec![1, 2], Some(5), 0)),
            _ => Err(BridgeError::from("Gone")),
        });

        assert_eq!(read.unwrap_err().message, "Gone");
    }

    /// The revisions stored before the hash was pinned stay the same.
    #[test]
    fn a_revision_keeps_the_value_it_was_stored_with() {
        let card = json!({"@type": "Card", "uid": "u1", "name": {"full": "Ada Lovelace"}});
        let event = json!({
            "id": "e1",
            "title": "Réunion",
            "start": "2026-10-13T09:00:00",
            "recurrenceOverrides": {"2026-10-20T09:00:00": {"excluded": true}},
        });

        assert_eq!(etag(&json!({})).unwrap(), "5477a4babbc26733");
        assert_eq!(etag(&card).unwrap(), "26986cdfe1f04538");
        assert_eq!(etag(&event).unwrap(), "491141ae554746a9");
    }

    #[test]
    fn a_capability_is_served_only_with_an_account_to_use_it_in() {
        let session = jmap_session(
            json!({
                "urn:ietf:params:jmap:core": {},
                "urn:ietf:params:jmap:mail": {},
                "urn:ietf:params:jmap:submission": {},
                "urn:ietf:params:jmap:contacts": {},
                "urn:ietf:params:jmap:calendars": {},
            }),
            json!({
                "urn:ietf:params:jmap:mail": "a1",
                "urn:ietf:params:jmap:contacts": "a1",
            }),
        );

        assert_eq!(
            served_capabilities(&session),
            [
                JMAP_MAIL_CAPABILITY,
                JMAP_SUBMISSION_CAPABILITY,
                JMAP_CONTACTS_CAPABILITY
            ],
            "calendars are advertised with no primary account"
        );
    }

    #[test]
    fn a_cached_session_serves_until_it_ages_or_its_api_fails() {
        let mut cache = SessionCache {
            entries: BTreeMap::new(),
        };
        let url = Url::parse("https://api.example.com/jmap/session").unwrap();
        let jane = session_key(&url, &SecretString::from("Bearer jane"));
        let other = session_key(&url, &SecretString::from("Bearer other"));
        let now = Instant::now();

        cache.put(jane.clone(), now, jmap_session(json!({}), json!({})));

        assert!(cache.get(&jane, now + Duration::from_secs(60)).is_some());
        assert!(
            cache.get(&other, now).is_none(),
            "another credential misses"
        );
        assert!(cache.get(&jane, now + SESSION_TTL).is_none());
        assert!(
            cache.get(&jane, now).is_none(),
            "an aged session is dropped"
        );

        cache.put(jane.clone(), now, jmap_session(json!({}), json!({})));
        cache.forget(&Url::parse("https://api.example.com/jmap/").unwrap());

        assert!(cache.get(&jane, now).is_none());

        // NOTE: a refreshed token is a new key; the old one goes once aged.
        cache.put(jane.clone(), now, jmap_session(json!({}), json!({})));
        cache.put(other, now + SESSION_TTL, jmap_session(json!({}), json!({})));

        assert_eq!(cache.entries.len(), 1);
    }
}
