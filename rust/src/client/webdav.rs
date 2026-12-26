//! # WebDAV
//!
//! The [`Webdav`] backend and its RFC 6578 `sync-collection` enumeration,
//! shared by CardDAV and CalDAV, which add their verbs in their domains.
//!
//! The enumeration is neither addressbook- nor calendar-shaped: it asks a
//! collection what changed since a token and answers hrefs and ETags.

use core::future::Future;
use std::{collections::HashSet, pin::pin};

use io_free::io::Io;
use io_http::coroutine::Http;
use io_webdav::{
    rfc4918::{GETETAG, send::WebdavSendError, typed::WebdavUnreadableEntry},
    rfc6578::sync_collection::{
        WebdavSyncCollectionError, WebdavSyncCollectionOptions, WebdavSyncDelta,
        webdav_sync_collection,
    },
};
use log::warn;
use url::Url;

use crate::{
    client::{Auth, Client, Host, USER_AGENT, http::HttpWay},
    error::{BridgeError, coroutine_error},
    mail::base64,
};

/// The vocabulary token of every WebDAV coroutine.
pub const IO: Io<Http> = Io::new();

/// How many truncated rounds one `sync-collection` drain follows, so a
/// server answering truncated forever cannot spin the sync.
const MAX_SYNC_ROUNDS: usize = 32;

/// A body a DAV server sent: the text the phone is shown, read lossily,
/// and, where the bytes are not UTF-8, their base64, what the store keeps
/// (a Latin-1 vCard 2.1 is stored as served, never with U+FFFD).
pub fn served(bytes: Vec<u8>) -> (String, Option<String>) {
    match String::from_utf8(bytes) {
        Ok(text) => (text, None),
        Err(err) => {
            let bytes = err.into_bytes();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            (text, Some(base64(&bytes)))
        }
    }
}

/// Whether a multiget row answered without its data names a member gone
/// (404, 410, RFC 4918 9.2.1); any other is read alone, and failing that
/// fails the fetch ([`unreadable`]).
pub fn gone_row(status: Option<u16>) -> bool {
    matches!(status, Some(404 | 410))
}

/// Whether a read of one member found it gone (404, 410).
pub fn is_gone(err: &BridgeError) -> bool {
    gone_row(err.status)
}

/// The failure of a member a multiget and a read alone both left unread:
/// the fetch fails rather than leave it out, which a complete round would
/// read as removed.
pub fn unreadable(url: &Url, id: &str, err: BridgeError) -> BridgeError {
    BridgeError {
        message: format!("{url}: {id} unreadable, read alone too: {}", err.message),
        status: err.status,
        ..Default::default()
    }
}

/// The ids of the rows a multiget left `unreadable` that are read alone:
/// every one the server did not answer as gone ([`gone_row`]).
pub fn alone_rows(unreadable: &[WebdavUnreadableEntry]) -> Vec<&str> {
    unreadable
        .iter()
        .filter(|entry| !gone_row(entry.status))
        .map(|entry| entry.id.as_str())
        .collect()
}

/// A member `id` of the collection at `url` read alone: what was read,
/// [`None`] when it is gone, else the fetch fails ([`unreadable`]).
pub fn alone_read<T>(
    url: &Url,
    id: &str,
    read: Result<T, BridgeError>,
) -> Result<Option<T>, BridgeError> {
    match read {
        Ok(read) => Ok(Some(read)),
        Err(err) if is_gone(&err) => Ok(None),
        Err(err) => Err(unreadable(url, id, err)),
    }
}

/// Keeps the body a GET `read` again ([`served`]) in place of the `text`
/// a multistatus held, when its bytes are not UTF-8 and so carry their
/// base64; else the body read first stays.
pub fn keep_served(text: &mut String, base64: &mut Option<String>, read: (String, Option<String>)) {
    if let (read, Some(read_base64)) = read {
        *text = read;
        *base64 = Some(read_base64);
    }
}

/// Whether a body read out of a multistatus may have lost bytes: io-webdav
/// reads the whole answer as UTF-8, each ill-formed sequence replaced by
/// U+FFFD, so a body holding one is read again by GET, whose bytes are the
/// server's ([`served`]).
pub fn maybe_lossy(text: &str) -> bool {
    text.contains('\u{fffd}')
}

/// A member href's resource name; [`None`] for the collection itself.
pub fn href_resource(href: &str) -> Option<String> {
    let name = href.trim_end_matches('/');
    let name = &name[name.rfind('/').map_or(0, |slash| slash + 1)..];

    if name.is_empty() || href.ends_with('/') {
        return None;
    }
    Some(name.to_string())
}

/// A WebDAV server signed in to.
pub struct Webdav<'c, H> {
    pub client: &'c mut Client<H>,
    pub auth: Auth<'c>,
}

impl<H: Host> Webdav<'_, H> {
    /// Runs a `sync-collection` REPORT on `url`, draining truncated pages.
    ///
    /// The drain follows each truncated page's token, [`MAX_SYNC_ROUNDS`] at
    /// most: a page cut short with no new token, or the last round spent,
    /// ends it, the delta answered `truncated` under the last token known,
    /// so the caller reads it as no complete listing (RFC 6578 section 3.6).
    /// The member rows the server refused (a 403, a 5xx) are kept as
    /// unreadable, which the caller reads as no complete listing either.
    ///
    /// Without the REPORT, the token-less `PROPFIND` fallback answers an
    /// initial round, and a round carrying a cursor answers [`None`] for the
    /// caller to re-run as one, as a rejected sync token does.
    pub fn sync_collection(
        &mut self,
        url: &Url,
        sync_token: Option<&str>,
        mut opts: WebdavSyncCollectionOptions,
    ) -> Result<Option<WebdavSyncDelta>, BridgeError> {
        let auth = self.auth.authorization()?;
        let mut token = sync_token.map(str::to_string);
        let mut delta = WebdavSyncDelta::default();
        let mut rounds = 0;

        loop {
            let coroutine = webdav_sync_collection(
                IO,
                url,
                Some(&auth),
                USER_AGENT,
                url.path(),
                token.as_deref(),
                &[GETETAG],
                opts,
            );
            let round = self.client.run_sync_collection(url, coroutine)?;
            let page = match sync_step(round, sync_token, token.as_deref(), opts.fallback) {
                SyncStep::Page(page) => page,
                SyncStep::StartOver => return Ok(None),
                SyncStep::Unenumerable => {
                    return Err(format!("Cannot enumerate the collection at {url}").into());
                }
                SyncStep::Fail(err) => return Err(err),
                SyncStep::List => {
                    opts.fallback = true;
                    token = None;
                    delta = WebdavSyncDelta::default();
                    continue;
                }
            };

            for entry in &page.unreadable {
                warn!("{url}: member {} unreadable: {:?}", entry.id, entry.status);
            }
            rounds += 1;

            match drain_page(&mut delta, page, token.as_deref(), rounds) {
                Drain::Whole => return Ok(Some(delta)),
                Drain::CutShort => {
                    warn!("{url}: listing cut short after {rounds} rounds, read as a delta");
                    return Ok(Some(delta));
                }
                Drain::Next(next) => token = Some(next),
            }
        }
    }
}

/// What a `sync-collection` drain does after one round answered.
#[derive(Debug)]
enum SyncStep {
    /// Takes the page into the delta.
    Page(WebdavSyncDelta),
    /// Answers no delta, for the caller to run a first round instead.
    StartOver,
    /// Starts again as the token-less `PROPFIND` listing.
    List,
    /// Fails: neither the REPORT nor the listing enumerates the collection.
    Unenumerable,
    /// Fails with the round's refusal.
    Fail(BridgeError),
}

/// What a drain does with `round`, asked from the caller's `cursor` and
/// sent under `token`, the listing already in use when `fallback`.
///
/// A rejected token, or a REPORT unsupported on a round carrying a cursor,
/// starts over. Without the REPORT, the listing enumerates; Google answers
/// a token-less `sync-collection` 400 (sync tokens at Depth 0 only), so
/// such a first round is listed instead, and so every round after it. Any
/// other failure surfaces as it is.
fn sync_step(
    round: SyncRound,
    cursor: Option<&str>,
    token: Option<&str>,
    fallback: bool,
) -> SyncStep {
    match round {
        SyncRound::Page(page) => SyncStep::Page(page),
        SyncRound::InvalidToken => SyncStep::StartOver,
        SyncRound::UnsupportedReport if fallback => SyncStep::Unenumerable,
        SyncRound::UnsupportedReport if cursor.is_some() => SyncStep::StartOver,
        SyncRound::BadRequest(_) if token.is_none() && !fallback => SyncStep::List,
        SyncRound::BadRequest(err) => SyncStep::Fail(err),
        SyncRound::UnsupportedReport => SyncStep::List,
    }
}

/// How a drain goes on after a page.
#[derive(Debug, Eq, PartialEq)]
enum Drain {
    /// The listing is whole.
    Whole,
    /// The listing stops cut short, answered truncated.
    CutShort,
    /// The next round goes under this token.
    Next(String),
}

/// Takes `page`, the `rounds`th of a drain sent under `token`, into
/// `delta`, the rows the server refused kept as unreadable.
///
/// The last page naming a member says where it stands: one gone may have
/// been written again before the next page. A page cut short with no new
/// token, or the last round spent, ends the drain, the delta truncated
/// under the last token known, so the caller reads it as no complete
/// listing (RFC 6578 section 3.6).
fn drain_page(
    delta: &mut WebdavSyncDelta,
    page: WebdavSyncDelta,
    token: Option<&str>,
    rounds: usize,
) -> Drain {
    let named = page.changed.iter().map(|change| &change.href);
    let named = named.chain(&page.vanished);
    let named = named.chain(page.unreadable.iter().map(|entry| &entry.href));
    let named: HashSet<&String> = named.collect();
    delta.changed.retain(|change| !named.contains(&change.href));
    delta.vanished.retain(|href| !named.contains(href));
    delta
        .unreadable
        .retain(|entry| !named.contains(&entry.href));

    delta.changed.extend(page.changed);
    delta.vanished.extend(page.vanished);
    delta.unreadable.extend(page.unreadable);

    if !page.truncated {
        delta.sync_token = page.sync_token;
        return Drain::Whole;
    }

    match page.sync_token {
        Some(next) if Some(next.as_str()) != token && rounds < MAX_SYNC_ROUNDS => Drain::Next(next),
        next => {
            delta.sync_token = next.or(token.map(str::to_string));
            delta.truncated = true;
            Drain::CutShort
        }
    }
}

impl<H: Host> Client<H> {
    /// Runs one `sync-collection` round on `target`, surfacing the
    /// refusals acted on.
    fn run_sync_collection(
        &mut self,
        target: &Url,
        coroutine: impl Future<Output = Result<WebdavSyncDelta, WebdavSyncCollectionError>>,
    ) -> Result<SyncRound, BridgeError> {
        let coroutine = pin!(coroutine);

        match self.http(HttpWay::fixed(target.as_str()), coroutine)? {
            Ok(delta) => Ok(SyncRound::Page(delta)),
            Err(WebdavSyncCollectionError::InvalidSyncToken) => Ok(SyncRound::InvalidToken),
            Err(WebdavSyncCollectionError::UnsupportedReport) => Ok(SyncRound::UnsupportedReport),
            Err(
                err @ WebdavSyncCollectionError::Send(WebdavSendError::HttpStatus {
                    status: 400,
                    ..
                }),
            ) => Ok(SyncRound::BadRequest(coroutine_error(&err))),
            Err(err) => Err(coroutine_error(&err)),
        }
    }
}

/// What one `sync-collection` round answered.
#[derive(Debug)]
enum SyncRound {
    /// The round ran and returned this page of the delta.
    Page(WebdavSyncDelta),
    /// The server rejected the sync token: enumerate from scratch.
    InvalidToken,
    /// No `sync-collection` REPORT: the `PROPFIND` fallback enumerates.
    UnsupportedReport,
    /// The server refused the request as malformed.
    BadRequest(BridgeError),
}

#[cfg(test)]
mod tests {
    use io_webdav::{
        rfc4918::typed::WebdavUnreadableEntry,
        rfc6578::sync_collection::{WebdavSyncChange, WebdavSyncDelta},
    };

    use url::Url;

    use crate::{
        client::webdav::{
            Drain, MAX_SYNC_ROUNDS, SyncRound, SyncStep, alone_read, alone_rows, drain_page,
            keep_served, maybe_lossy, served, sync_step,
        },
        error::BridgeError,
        mail::unbase64,
    };

    /// A body read whole crosses as the bytes its server sent, a Latin-1
    /// one included, beside the text the phone is shown: a multistatus
    /// body holding U+FFFD is read again by GET, and the bytes that GET
    /// served are kept as base64.
    #[test]
    fn a_body_read_whole_keeps_the_bytes_served() {
        let bytes = b"BEGIN:VCARD\r\nVERSION:2.1\r\nFN:Ren\xe9\r\nEND:VCARD\r\n".to_vec();
        let mut text = String::from_utf8_lossy(&bytes).into_owned();
        let mut base64 = None;
        assert!(maybe_lossy(&text), "a lossy multistatus body is read again");

        keep_served(&mut text, &mut base64, served(bytes.clone()));

        assert_eq!(unbase64(base64.as_deref().unwrap()).unwrap(), bytes);
        assert!(text.contains("FN:Ren\u{fffd}"));
    }

    /// A body served as UTF-8 crosses as its text alone, and a read again
    /// that came back UTF-8 changes nothing.
    #[test]
    fn a_body_served_as_utf8_is_its_text() {
        let utf8 = "BEGIN:VCARD\r\nFN:Ren\u{e9}\r\nEND:VCARD\r\n";
        assert_eq!(served(utf8.as_bytes().to_vec()), (utf8.to_string(), None));
        assert!(!maybe_lossy(utf8));

        let mut text = String::from("held");
        let mut base64 = None;
        keep_served(&mut text, &mut base64, served(utf8.as_bytes().to_vec()));
        assert_eq!((text.as_str(), base64), ("held", None));
    }

    /// A multiget row unreadable, `id` answered `status`.
    fn row(id: &str, status: u16) -> WebdavUnreadableEntry {
        WebdavUnreadableEntry {
            id: id.into(),
            href: format!("/cal/{id}"),
            status: Some(status),
            ..Default::default()
        }
    }

    /// A row the server refused is read alone, a gone one is not: a member
    /// not answered as gone is never left out, so a complete round never
    /// retires it; a lone read finding it gone leaves it out.
    #[test]
    fn a_multiget_row_refused_is_read_alone() {
        let url: Url = "https://dav.example.com/cal/".parse().unwrap();
        let rows = [row("e2.ics", 403), row("e3.ics", 404), row("e4.ics", 410)];
        let gone = BridgeError {
            status: Some(410),
            ..BridgeError::from("Gone")
        };

        assert_eq!(alone_rows(&rows), ["e2.ics"]);
        assert_eq!(alone_read(&url, "e2.ics", Ok("Two")).unwrap(), Some("Two"));
        assert_eq!(alone_read::<&str>(&url, "e2.ics", Err(gone)).unwrap(), None);
    }

    /// A row still unreadable alone fails the read, which fails the round,
    /// the failure naming the member and keeping its status.
    #[test]
    fn a_multiget_row_unreadable_alone_fails_the_read() {
        let url: Url = "https://dav.example.com/cal/".parse().unwrap();
        let refused = BridgeError {
            status: Some(403),
            ..BridgeError::from("Forbidden")
        };

        let err = alone_read::<&str>(&url, "e2.ics", Err(refused)).unwrap_err();

        assert_eq!(err.status, Some(403));
        assert!(err.message.contains("e2.ics unreadable"), "{}", err.message);
    }

    /// A page naming `c1.vcf` changed, cut short when `truncated`, under
    /// `token` when it names one.
    fn page(truncated: bool, token: Option<&str>) -> WebdavSyncDelta {
        WebdavSyncDelta {
            changed: vec![WebdavSyncChange {
                href: "/book/c1.vcf".into(),
                etag: Some("e1".into()),
            }],
            sync_token: token.map(str::to_string),
            truncated,
            ..Default::default()
        }
    }

    /// A drain keeps the member rows the server refused, so the caller
    /// knows the listing is not the whole collection.
    #[test]
    fn a_drain_keeps_the_rows_it_could_not_read() {
        let mut delta = WebdavSyncDelta::default();
        let mut refused = page(false, Some("t1"));
        refused.unreadable.push(WebdavUnreadableEntry {
            id: "c2.vcf".into(),
            href: "/book/c2.vcf".into(),
            status: Some(403),
            ..Default::default()
        });

        let drain = drain_page(&mut delta, refused, None, 1);

        assert_eq!(drain, Drain::Whole);
        assert_eq!(delta.changed.len(), 1);
        assert_eq!(delta.unreadable.len(), 1, "{:?}", delta.unreadable);
        assert_eq!(delta.unreadable[0].status, Some(403));
        assert_eq!(delta.sync_token.as_deref(), Some("t1"));
        assert!(!delta.truncated);
    }

    /// A page cut short with no new token, or with the token it was asked
    /// under, ends the drain truncated under the last token known; a new
    /// token is followed until the rounds run out.
    #[test]
    fn a_drain_cut_short_with_no_token_stops_and_says_so() {
        let mut delta = WebdavSyncDelta::default();
        let drain = drain_page(&mut delta, page(true, None), Some("t0"), 1);
        assert_eq!(drain, Drain::CutShort);
        assert!(delta.truncated, "a cut listing is not whole");
        assert_eq!(delta.sync_token.as_deref(), Some("t0"));

        let mut delta = WebdavSyncDelta::default();
        let drain = drain_page(&mut delta, page(true, Some("t0")), Some("t0"), 1);
        assert_eq!(drain, Drain::CutShort, "a stalled token");

        let mut delta = WebdavSyncDelta::default();
        let drain = drain_page(&mut delta, page(true, Some("t1")), Some("t0"), 1);
        assert_eq!(drain, Drain::Next("t1".into()));
        assert!(!delta.truncated);
        let mut second = page(true, Some("t2"));
        second.changed[0].href = "/book/c2.vcf".into();
        let last = drain_page(&mut delta, second, Some("t1"), MAX_SYNC_ROUNDS);
        assert_eq!(last, Drain::CutShort, "the last round spent");
        assert_eq!(delta.sync_token.as_deref(), Some("t2"));
        assert_eq!(delta.changed.len(), 2, "each page's members once");
    }

    /// The last page naming a member says where it stands. One gone, then
    /// written again before the next page, read as gone: the phone dropped
    /// it, the token past both.
    #[test]
    fn a_member_stands_where_the_last_page_naming_it_says() {
        let mut first = page(true, Some("t1"));
        first.vanished.push("/book/c2.vcf".into());
        let mut second = page(false, Some("t2"));
        second.changed[0].href = "/book/c2.vcf".into();
        second.vanished.push("/book/c1.vcf".into());

        let mut delta = WebdavSyncDelta::default();
        drain_page(&mut delta, first, Some("t0"), 1);
        let drain = drain_page(&mut delta, second, Some("t1"), 2);

        assert_eq!(drain, Drain::Whole);
        assert_eq!(delta.changed.len(), 1, "{:?}", delta.changed);
        assert_eq!(delta.changed[0].href, "/book/c2.vcf");
        assert_eq!(delta.vanished, ["/book/c1.vcf"]);
    }

    /// A refusal of status 400 from Google.
    fn bad_request() -> BridgeError {
        BridgeError {
            status: Some(400),
            ..BridgeError::from("400 Bad Request")
        }
    }

    /// A REPORT unsupported (405, 501) on a first round, or answered 400 to
    /// a token-less one, restarts as the `PROPFIND` listing; one the listing
    /// already ran cannot enumerate; on a round carrying a cursor, it
    /// starts over as a first round, as a rejected token does.
    #[test]
    fn existing_report_refusals_still_use_the_listing_fallback() {
        let step = |round, cursor, token, fallback| {
            format!("{:?}", sync_step(round, cursor, token, fallback))
        };

        assert_eq!(
            step(SyncRound::UnsupportedReport, None, None, false),
            "List"
        );
        assert_eq!(
            step(SyncRound::BadRequest(bad_request()), None, None, false),
            "List"
        );
        assert_eq!(
            step(SyncRound::UnsupportedReport, None, None, true),
            "Unenumerable"
        );
        assert_eq!(
            step(SyncRound::UnsupportedReport, Some("c1"), Some("c1"), false),
            "StartOver"
        );
        assert_eq!(
            step(SyncRound::InvalidToken, Some("c1"), Some("c1"), false),
            "StartOver"
        );
    }

    /// A 400 to a round sent under a token, or once the listing runs, is
    /// no missing REPORT: it surfaces with its status.
    #[test]
    fn real_http_failures_are_not_reinterpreted_as_missing_report_support() {
        for (token, fallback) in [(Some("t1"), false), (None, true)] {
            match sync_step(SyncRound::BadRequest(bad_request()), None, token, fallback) {
                SyncStep::Fail(err) => assert_eq!(err.status, Some(400)),
                step => panic!("{step:?}"),
            }
        }
        assert!(matches!(
            sync_step(SyncRound::Page(page(false, None)), None, None, false),
            SyncStep::Page(_)
        ));
    }
}
