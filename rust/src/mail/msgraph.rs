//! # Microsoft Graph mail
//!
//! The mail verbs of the [`Msgraph`] backend: mail folders as mailboxes,
//! messages read as their RFC 5322 source, so the store and the parser
//! stay the ones the other backends use.
//!
//! A folder has one message delta link, made with no filter: its first
//! pass names every message by id, and every later delta reports a change
//! whatever the message's date, so it serves any scope and a widening
//! relists nothing.
//!
//! Mail itself is listed by band: a first chunk, a widening and the fill
//! list only the band they lack by `/messages` on `sentDateTime`, named by
//! the summary `$select`.

use core::cmp::Ordering;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

use io_msgraph::v1::{
    field::MsgraphField,
    rest::{
        batch::{
            MSGRAPH_BATCH_MAX_REQUESTS, MsgraphBatchRequest, MsgraphBatchResponse, msgraph_batch,
        },
        users::{
            mail_folders::{
                MsgraphMailFolder,
                child_folders::msgraph_mail_child_folder_list,
                get::msgraph_mail_folder_get,
                list::{
                    MsgraphMailFolderListParams, MsgraphMailFolderListResponse,
                    msgraph_mail_folder_list,
                },
            },
            messages::{
                MsgraphFlagStatus, MsgraphFollowupFlag, MsgraphMessage, MsgraphRecipient,
                copy::msgraph_message_copy,
                delta::{
                    MsgraphMessageDelta, MsgraphMessageDeltaParams, MsgraphMessageDeltaResponse,
                    msgraph_message_delta_from_link, msgraph_message_delta_with_params,
                },
                get_raw::msgraph_message_get_raw,
                list::{
                    MsgraphMessageListParams, MsgraphMessageListResponse, msgraph_message_list,
                },
                r#move::msgraph_message_move,
                update::msgraph_message_update,
            },
            send_mail::msgraph_mail_send_mime,
        },
    },
    send::{MSGRAPH_API_BASE, MsgraphNoResponse, MsgraphRequest, MsgraphSendError, msgraph_send},
};

use io_pimdir::summary::{
    PimdirAddress, PimdirSummary,
    mail::{PimdirMailSummary, derive_meta, message_id},
};
use log::{debug, warn};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::{from_str, to_string};
use url::Url;

use crate::{
    client::{
        Host,
        msgraph::{IO, Msgraph, graph_url, parse_graph_url, relative},
        throttle::WAIT_BUDGET,
    },
    error::{BridgeError, converged, coroutine_error},
    mail::{
        Mailbox, SendFailure,
        listing::{Floor, GRAPH_PAGE, Listing, MailPage, MailRequest, Named, Scope, flags, utc},
        path_label, path_segment, source_path,
    },
};

/// The well-known name Graph gives the trash (`Deleted Items`).
const TRASH: &str = "deleteditems";

/// The other well-known folders a pass is ordered by, with the role each
/// is in pimdir's vocabulary.
const WELL_KNOWN: [(&str, &str); 4] = [
    ("inbox", "inbox"),
    ("sentitems", "sent"),
    ("drafts", "drafts"),
    ("junkemail", "junk"),
];

/// The `$select` of a band's `/messages` page and of a message read by
/// id: what Annex A's summary and addresses read, and the markers.
///
/// `internetMessageHeaders` is the raw read a member is named from
/// (pimdir STORAGE Annex A.1), answered whole or not at all: every header
/// field of the message on each row, the trace fields included. The
/// decoded members name a row Graph answers none for, its date
/// `sentDateTime`, never the reception.
const MESSAGE_SELECT: &str = "id,subject,from,toRecipients,ccRecipients,sentDateTime,isRead,\
flag,hasAttachments,internetMessageId,internetMessageHeaders";

/// The `$expand` riding along [`MESSAGE_SELECT`]: the MAPI
/// `PidTagMessageSize` (`Integer 0x0E08`), the size Exchange states for
/// the message, as IMAP's `RFC822.SIZE` does.
const MESSAGE_EXPAND: &str = "singleValueExtendedProperties($filter=id eq 'Integer 0x0E08')";

impl<H: Host> Msgraph<'_, H> {
    /// Reads the inbox's folder, so a session that cannot authenticate
    /// fails when it is opened rather than on the first verb that uses it.
    pub fn check_mail(&mut self) -> Result<(), BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_mail_folder_get(IO, &auth, "me", "inbox");
        self.run(coroutine)?;
        Ok(())
    }

    /// The mail folders as `(id, mailbox)`, each named by its `/`-joined path
    /// of names, each name escaped ([`path_segment`]) so two never meet.
    ///
    /// Ancestors' names first, as IMAP names a hierarchy. Graph v1.0 tells no
    /// role: each is asked for by its well-known name, recognised by id. Only
    /// the trash, which a delete needs, is required; others missing go unsaid.
    pub fn list_mailboxes(&mut self) -> Result<Vec<(String, Mailbox)>, BridgeError> {
        let auth = self.auth();

        let coroutine = msgraph_mail_folder_get(IO, &auth, "me", TRASH);
        let mut roles = vec![(self.run(coroutine)?.id, "trash")];
        for (known, role) in WELL_KNOWN {
            let coroutine = msgraph_mail_folder_get(IO, &auth, "me", known);
            match self.run(coroutine) {
                Ok(folder) => roles.push((folder.id, role)),
                Err(err) => debug!("no well-known folder {known}: {err}"),
            }
        }

        let params = MsgraphMailFolderListParams {
            top: Some(100),
            ..Default::default()
        };

        let coroutine = msgraph_mail_folder_list(IO, &auth, "me", &params);
        let first = self.run(coroutine)?;
        let top = self.folder_pages(&auth, first)?;
        graph_roster(top, &roles, |folder| {
            let coroutine = msgraph_mail_child_folder_list(IO, &auth, "me", &folder.id, &params);
            let first = self.run(coroutine)?;
            self.folder_pages(&auth, first)
        })
    }

    /// Every folder of a listing, following its next links.
    fn folder_pages(
        &mut self,
        auth: &SecretString,
        mut page: MsgraphMailFolderListResponse,
    ) -> Result<Vec<MsgraphMailFolder>, BridgeError> {
        let mut folders = Vec::new();

        loop {
            folders.extend(page.value);
            match page.next_link {
                Some(next) => {
                    let url = parse_graph_url(&next)?;
                    let request = MsgraphRequest::get(auth, url);
                    page = self.run(msgraph_send::<_, MsgraphMailFolderListResponse>(
                        IO, request,
                    ))?;
                }
                None => return Ok(folders),
            }
        }
    }

    /// Takes a folder's newest messages below the floor's ceiling until its
    /// chunk is full, listed by `sentDateTime` (which Graph filters on
    /// exactly, not always the `Date` header), that alone selected.
    pub fn floor(&mut self, folder_id: &str, floor: &mut Floor) -> Result<(), BridgeError> {
        let auth = self.auth();
        let filter = floor
            .scope()
            .until
            .as_deref()
            .map(|until| format!("sentDateTime lt {until}"));
        let top = floor.count().min(GRAPH_PAGE as usize) as u32;
        let params = MsgraphMessageListParams {
            top: Some(top),
            select: Some("id,sentDateTime"),
            filter: filter.as_deref(),
            orderby: Some("sentDateTime desc"),
            ..Default::default()
        };

        let coroutine = msgraph_message_list(IO, &auth, "me", Some(folder_id), &params, None);
        let mut page = self.run(coroutine)?;
        loop {
            for message in &page.value {
                let date = message.sent_date_time.as_deref().and_then(utc);
                if floor.take(date.as_deref()) {
                    return Ok(());
                }
            }
            let Some(next) = page.next_link.take() else {
                return Ok(());
            };
            let url = parse_graph_url(&next)?;
            let request = MsgraphRequest::get(&auth, url);
            page = self.run(msgraph_send::<_, MsgraphMessageListResponse>(IO, request))?;
        }
    }

    /// Adds or removes a marker; a message gone stays gone ([`converged`]).
    ///
    /// `\Seen` is `isRead` and `\Flagged` the follow-up flag. Graph keeps
    /// no answered marker and no deleted one, so the other two are
    /// refused the way the JMAP side refuses what it cannot express.
    pub fn set_flag(&mut self, id: &str, flag: &str, add: bool) -> Result<(), BridgeError> {
        let mut patch = MsgraphMessage::default();
        match flag {
            "\\Seen" => patch.is_read = Some(add),
            "\\Flagged" => {
                let status = if add {
                    MsgraphFlagStatus::Flagged
                } else {
                    MsgraphFlagStatus::NotFlagged
                };
                patch.flag = Some(MsgraphFollowupFlag {
                    flag_status: Some(status),
                });
            }
            other => return Err(format!("No Graph property for the marker `{other}`").into()),
        }

        let auth = self.auth();
        let coroutine = msgraph_message_update(IO, &auth, "me", id, &patch);
        converged(self.run(coroutine))?;
        Ok(())
    }

    /// Moves one message into the folder `to` (a folder id), answering the
    /// id Graph gives the moved message, a move changing it; one gone stays
    /// gone ([`converged`]) and states none.
    pub fn relocate_message(&mut self, id: &str, to: &str) -> Result<Option<String>, BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_message_move(IO, &auth, "me", id, to);
        let moved = converged(self.run(coroutine))?;
        Ok(moved.map(|message| message.id).filter(|id| !id.is_empty()))
    }

    /// Copies one message into the folder `to` (a folder id), failing
    /// with the 404 of a message gone for the caller to refuse; skipped when
    /// `to` holds its `internetMessageId`.
    pub fn copy_message(&mut self, id: &str, to: &str) -> Result<(), BridgeError> {
        if self.holds_copy(id, to)? {
            return Ok(());
        }
        let auth = self.auth();
        let coroutine = msgraph_message_copy(IO, &auth, "me", id, to);
        self.run(coroutine)?;
        Ok(())
    }

    /// Whether the folder `to` holds the `internetMessageId` of message `id`
    /// ([`copy_probe`]).
    fn holds_copy(&mut self, id: &str, to: &str) -> Result<bool, BridgeError> {
        let auth = self.auth();
        let mut url = graph_url(&format!("me/messages/{id}"))?;
        url.query_pairs_mut()
            .append_pair("$select", "internetMessageId");
        let request = MsgraphRequest::get(&auth, url);
        let message = self.run(msgraph_send::<_, MsgraphMessage>(IO, request))?;
        let Some(internet) = message.internet_message_id else {
            return Ok(false);
        };

        let request = MsgraphRequest::get(&auth, copy_probe(to, &internet)?);
        let page = self.run(msgraph_send::<_, MsgraphMessageListResponse>(IO, request))?;
        Ok(!page.value.is_empty())
    }

    /// Deletes one message for good, past `Recoverable Items`
    /// (`permanentDelete`), which io-msgraph has no coroutine for; one
    /// gone already is deleted ([`converged`]).
    pub fn destroy_message(&mut self, id: &str) -> Result<(), BridgeError> {
        let auth = self.auth();
        let request =
            MsgraphRequest::with_method(&auth, "POST", permanent_delete_url(id)?, None, Vec::new());
        let send = msgraph_send::<_, MsgraphNoResponse>(IO, request);
        converged(self.run(send))?;
        Ok(())
    }

    /// Sends one RFC 5322 message, Graph filing the copy in `Sent Items`
    /// itself.
    ///
    /// A failure past the request written whole with no status read back
    /// may have sent it ([`SendFailure::taken`]): only a request never
    /// built did not.
    pub fn send_message(&mut self, raw: &[u8]) -> Result<(), SendFailure> {
        let auth = self.auth();
        let coroutine = msgraph_mail_send_mime(IO, &auth, "me", raw);
        match self.try_run(coroutine) {
            Ok(Ok(_)) => Ok(()),
            Ok(Err(err)) => Err(SendFailure {
                taken: send_taken(&err),
                error: coroutine_error(&err),
            }),
            Err(error) => Err(SendFailure {
                taken: self.client.sent(),
                error,
            }),
        }
    }
}

/// The folders of a mailbox roster as `(id, mailbox)`, from the top-level
/// `folders` down, each folder's children read by `children`, each named
/// by its `/`-joined path of escaped names ([`path_segment`]), its role by
/// its id among `roles`.
fn graph_roster(
    folders: Vec<MsgraphMailFolder>,
    roles: &[(String, &str)],
    mut children: impl FnMut(&MsgraphMailFolder) -> Result<Vec<MsgraphMailFolder>, BridgeError>,
) -> Result<Vec<(String, Mailbox)>, BridgeError> {
    let mut pending: Vec<(String, MsgraphMailFolder)> = folders
        .into_iter()
        .map(|folder| (path_segment(&folder.display_name), folder))
        .collect();

    let mut mailboxes = Vec::new();
    while let Some((path, folder)) = pending.pop() {
        if folder.child_folder_count.unwrap_or(0) > 0 {
            for child in children(&folder)? {
                pending.push((
                    format!("{path}/{}", path_segment(&child.display_name)),
                    child,
                ));
            }
        }

        let role = roles
            .iter()
            .find(|(id, _)| *id == folder.id)
            .map_or("", |(_, role)| *role);
        mailboxes.push((
            folder.id,
            Mailbox {
                label: path_label(&path),
                name: path,
                role: role.into(),
            },
        ));
    }

    Ok(mailboxes)
}

/// The listing of the folder `to` that holds a message whose
/// `internetMessageId` is `internet`, its quotes doubled (OData).
fn copy_probe(to: &str, internet: &str) -> Result<Url, BridgeError> {
    let filter = format!("internetMessageId eq '{}'", internet.replace('\'', "''"));
    let mut url = graph_url(&format!("me/mailFolders/{to}/messages"))?;
    url.query_pairs_mut()
        .append_pair("$filter", &filter)
        .append_pair("$select", "id")
        .append_pair("$top", "1");
    Ok(url)
}

/// Whether a failed send may have gone out: any failure but a request
/// never built (an argument refused, a URL or a body that would not
/// build) or a status Graph answered.
fn send_taken(err: &MsgraphSendError) -> bool {
    !matches!(
        err,
        MsgraphSendError::ParseUrl(_)
            | MsgraphSendError::SerializeRequest(_)
            | MsgraphSendError::InvalidRequest(_)
            | MsgraphSendError::Api(_)
    )
}

/// What a delta link is kept under as a checkpoint: a link made with no
/// filter, which reports a change whatever the message's date.
///
/// A checkpoint without it was made under a reception filter, bound to
/// it: it is refused, and the round it opens makes the unfiltered one.
const DELTA_CHECKPOINT: &str = "graph-delta:";

/// What a round's cursor starts with while it lists a band by
/// `/messages`, the rest the band's [`Ceiling`] as JSON.
const BAND_CURSOR: &str = "band:";

/// What a round's cursor starts with while it walks the unfiltered
/// delta's first pass, the rest Graph's next link.
const DELTA_CURSOR: &str = "delta:";

/// The `$select` of the unfiltered delta: the markers, and `sentDateTime`
/// narrowing it to the scope, all a change needs where the store names
/// the message already. The delta link keeps it for every later delta.
const DELTA_SELECT: &str = "id,sentDateTime,isRead,flag";

/// One page of the plain `/messages` list.
pub struct MessagesPage {
    /// The messages of the page.
    pub value: Vec<MsgraphMessage>,
    /// Whether Graph holds more past them.
    pub more: bool,
}

/// A band of `sentDateTime`, which Graph filters on exactly: stamped at
/// submission, it need not be the `Date` header.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Band {
    /// The oldest `sentDateTime` in the band.
    pub since: Option<String>,
    /// The `sentDateTime` the band stays below.
    pub until: Option<String>,
    /// Whether `until` is in, for a page resuming within one second.
    pub inclusive: bool,
}

impl Band {
    /// The `$filter` of the band, [`None`] for an open one.
    pub fn filter(&self) -> Option<String> {
        let since = self
            .since
            .as_deref()
            .map(|since| format!("sentDateTime ge {since}"));
        let until = self.until.as_deref().map(|until| match self.inclusive {
            true => format!("sentDateTime le {until}"),
            false => format!("sentDateTime lt {until}"),
        });
        match (since, until) {
            (Some(since), Some(until)) => Some(format!("{since} and {until}")),
            (since, until) => since.or(until),
        }
    }
}

/// Where a band's listing resumes: below the oldest `Date` reached, that
/// second included so none a page cut off is lost, those listed in `seen`.
///
/// Not Graph's next link: it pages by `$skip`, so a message removed from
/// the pages before shifts the rest up and one would never be listed.
#[derive(Debug, Default, Deserialize, Serialize, Eq, PartialEq)]
struct Ceiling {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    until: Option<String>,
    #[serde(default, skip_serializing_if = "core::ops::Not::not")]
    inclusive: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    seen: Vec<String>,
}

/// Graph folder listing: a folder's pages, over the plain `/messages`
/// list and its unfiltered message delta.
impl<H: Host> Msgraph<'_, H> {
    /// One page of a folder's listing (pimdir SYNC §4, §5), bound to no scope.
    ///
    /// `scope_bound` false, the folder's one delta being unfiltered. A delta is
    /// one page ([`changes`]), a 410 or filtered link refused; a first chunk or
    /// band round lists by `/messages`, a `covered` one the delta's first pass.
    pub fn list_page(
        &mut self,
        folder: &str,
        request: &MailRequest,
    ) -> Result<MailPage, BridgeError> {
        let scope = &request.scope;

        match route(request) {
            Route::Rejected => Ok(MailPage::rejected()),
            Route::Delta(link) => {
                let mut items = Vec::new();
                let mut vanished = Vec::new();
                let mut next = link.to_string();
                loop {
                    let Some(page) = self.message_delta(folder, Some(&next))? else {
                        return Ok(MailPage::rejected());
                    };
                    changes(page.value, scope, &mut items, &mut vanished);
                    // NOTE: a delta is one page however many Graph cuts
                    // it into.
                    match (page.next_link, page.delta_link) {
                        (Some(link), _) => next = link,
                        (None, Some(link)) => {
                            let checkpoint = format!("{DELTA_CHECKPOINT}{link}");
                            return Ok(MailPage::delta(items, vanished, checkpoint));
                        }
                        (None, None) => return Err("Graph delta page with no link".into()),
                    }
                }
            }
            Route::DeltaPage(link) => self.delta_page(folder, link, scope),
            Route::Band(ceiling) => self.band_page(folder, scope, ceiling),
        }
    }

    /// One page of a band listed by `/messages`, newest `sentDateTime` first,
    /// below the ceiling, the next resuming below the oldest it reached.
    ///
    /// The first page has none, the scope's floor alone: a message is
    /// submitted after its `Date`, so a ceiling on `sentDateTime` would miss
    /// one the band holds by its `Date`.
    ///
    /// No checkpoint: a band round keeps the source's, and a first chunk
    /// lands before any delta link exists. Every page is narrowed (SYNC
    /// §4): the `sentDateTime` filter misses an undated message and one it
    /// does not date as `Date` does, so the last page hands the folder's
    /// every id ([`Self::folder_ids`]).
    fn band_page(
        &mut self,
        folder: &str,
        scope: &Scope,
        ceiling: Ceiling,
    ) -> Result<MailPage, BridgeError> {
        let band = band_of(scope, &ceiling);
        let page = self.band_messages(folder, &band, GRAPH_PAGE)?;
        band_round_page(ceiling, page, scope, || self.folder_ids(folder))
    }

    /// Every message id a folder holds, `/messages` selecting the id alone
    /// and paged by `$skip`, 1,000 a request: the enumeration a narrowed
    /// round hands on its last page (SYNC §4).
    fn folder_ids(&mut self, folder: &str) -> Result<Vec<String>, BridgeError> {
        let auth = self.auth();
        enumerate_ids(|skip| {
            let params = MsgraphMessageListParams {
                top: Some(GRAPH_PAGE),
                skip,
                select: Some("id"),
                ..Default::default()
            };
            let coroutine = msgraph_message_list(IO, &auth, "me", Some(folder), &params, None);
            self.run(coroutine)
        })
    }

    /// One page of the unfiltered delta's first pass, as a round page: the
    /// next link the cursor, the last page's delta link the checkpoint.
    ///
    /// A row is kept by its `sentDateTime` ([`changes`]), so under a bounded
    /// scope every page is narrowed (SYNC §4) and the last hands the folder's
    /// every id ([`Self::folder_ids`]). A next link Graph expired restarts
    /// the round.
    fn delta_page(
        &mut self,
        folder: &str,
        link: Option<&str>,
        scope: &Scope,
    ) -> Result<MailPage, BridgeError> {
        let Some(page) = self.message_delta(folder, link)? else {
            if link.is_some() {
                return Ok(MailPage::rejected());
            }
            return Err("Graph refused a new message delta".into());
        };

        delta_round_page(page, scope, || self.folder_ids(folder))
    }

    /// Names the messages a delta listed by id alone, as the summary
    /// `$select` reads them; a message gone since the delta is left out.
    pub fn name_messages(&mut self, ids: &[String]) -> Result<Vec<Named>, BridgeError> {
        let read = self.read_messages(ids)?;
        let mut items = Vec::with_capacity(read.len());
        for message in read {
            named(message, &Scope::default(), &mut items);
        }
        Ok(items)
    }

    /// The newest messages of a folder's band first, `top` at most, with
    /// the summary `$select`; `more` when Graph holds more past them.
    fn band_messages(
        &mut self,
        folder: &str,
        band: &Band,
        top: u32,
    ) -> Result<MessagesPage, BridgeError> {
        let auth = self.auth();
        let filter = band.filter();
        let params = band_params(filter.as_deref(), top);
        let coroutine = msgraph_message_list(IO, &auth, "me", Some(folder), &params, None);
        let page = self.run(coroutine)?;
        Ok(MessagesPage {
            more: page.next_link.is_some(),
            value: page.value,
        })
    }

    /// One page of a folder's unfiltered delta: its first, or the one
    /// `link` names (a next link or a delta link). [`None`] when Graph
    /// expired the link (410).
    fn message_delta(
        &mut self,
        folder: &str,
        link: Option<&str>,
    ) -> Result<Option<MsgraphMessageDeltaResponse>, BridgeError> {
        let auth = self.auth();
        let page = match link {
            Some(link) => {
                let size = Some(GRAPH_PAGE);
                self.run(msgraph_message_delta_from_link(IO, &auth, link, size))
            }
            None => {
                let params = MsgraphMessageDeltaParams {
                    select: Some(DELTA_SELECT),
                    filter: None,
                    expand: None,
                    max_page_size: Some(GRAPH_PAGE),
                };
                let folder = Some(folder);
                self.run(msgraph_message_delta_with_params(
                    IO, &auth, "me", folder, &params,
                ))
            }
        };
        match page {
            Ok(page) => Ok(Some(page)),
            Err(err) if delta_expired(err.status, link) => Ok(None),
            Err(err) => Err(err),
        }
    }

    /// The messages of `ids` read with the summary `$select` by `$batch`
    /// calls of 20 GETs, those gone left out.
    ///
    /// A GET the batch could not serve goes again alone, where the transport
    /// rides out throttling.
    fn read_messages(&mut self, ids: &[String]) -> Result<Vec<MsgraphMessage>, BridgeError> {
        let auth = self.auth();
        let mut read = Vec::with_capacity(ids.len());
        let mut again = Vec::new();
        for chunk in ids.chunks(MSGRAPH_BATCH_MAX_REQUESTS) {
            let requests: Vec<MsgraphBatchRequest> = chunk
                .iter()
                .enumerate()
                .map(|(index, id)| {
                    Ok(MsgraphBatchRequest {
                        id: index.to_string(),
                        method: String::from("GET"),
                        url: relative(&message_url(id)?),
                        ..Default::default()
                    })
                })
                .collect::<Result<_, BridgeError>>()?;
            let coroutine = msgraph_batch(IO, &auth, &requests);
            let replies = self.run(coroutine)?;
            for reply in replies.responses {
                let Some(id) = reply
                    .id
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| chunk.get(index))
                else {
                    continue;
                };
                match batch_item(reply) {
                    Item::Read(message) => read.push(*message),
                    Item::Gone => (),
                    Item::Again => again.push(id.clone()),
                }
            }
        }

        for id in again {
            let request = MsgraphRequest::get(&auth, message_url(&id)?);
            match self.run(msgraph_send::<_, MsgraphMessage>(IO, request)) {
                Ok(message) => read.push(message),
                Err(err) if err.status == Some(404) => (),
                Err(err) => return Err(err),
            }
        }
        Ok(read)
    }
}

/// Where a page of a folder's listing is read from ([`route`]).
#[derive(Debug, Eq, PartialEq)]
enum Route<'a> {
    /// A checkpoint or a cursor from before: the round restarts.
    Rejected,
    /// A delta from the link a checkpoint holds.
    Delta(&'a str),
    /// A page of the unfiltered delta's first pass, its first or the one
    /// its next link names.
    DeltaPage(Option<&'a str>),
    /// A page of a band listed by `/messages`, below its ceiling.
    Band(Ceiling),
}

/// Where the page `request` asks is read from: a delta from its checkpoint
/// (one made under a reception filter refused), the delta's first pass for
/// a round the coverage holds, a band for a first chunk, a widening or a
/// band round, a round resuming where its cursor says.
fn route(request: &MailRequest) -> Route<'_> {
    match &request.listing {
        Listing::Delta { checkpoint } => match checkpoint.strip_prefix(DELTA_CHECKPOINT) {
            Some(link) => Route::Delta(link),
            None => Route::Rejected,
        },
        Listing::Round { cursor: None, band } if !band && request.covered => Route::DeltaPage(None),
        Listing::Round { cursor: None, .. } => Route::Band(Ceiling::default()),
        Listing::Round {
            cursor: Some(cursor),
            ..
        } => {
            if let Some(link) = cursor.strip_prefix(DELTA_CURSOR) {
                return Route::DeltaPage(Some(link));
            }
            match cursor
                .strip_prefix(BAND_CURSOR)
                .and_then(|ceiling| from_str::<Ceiling>(ceiling).ok())
            {
                Some(ceiling) => Route::Band(ceiling),
                // NOTE: a cursor from before (a filtered delta's next
                // link) restarts the round.
                None => Route::Rejected,
            }
        }
    }
}

/// Whether a delta failing with `status` failed on a link Graph expired
/// (410), which a new first pass replaces; a first page failing so fails.
fn delta_expired(status: Option<u16>, link: Option<&str>) -> bool {
    status == Some(410) && link.is_some()
}

/// The band a page lists: from the scope's floor alone below the ceiling.
///
/// The first page has none: a message is submitted after its `Date`, so a
/// ceiling on `sentDateTime` would miss one the band holds by its `Date`.
fn band_of(scope: &Scope, ceiling: &Ceiling) -> Band {
    Band {
        since: scope.since.clone(),
        until: ceiling.until.clone(),
        inclusive: ceiling.inclusive,
    }
}

/// One band page's members, those `ceiling` saw left out, and the ceiling
/// the next page resumes below: [`None`] on the band's last page.
fn next_ceiling(
    ceiling: Ceiling,
    page: MessagesPage,
    scope: &Scope,
) -> (Vec<Named>, Option<Ceiling>) {
    let mut items = Vec::with_capacity(page.value.len());
    let mut fresh = 0;
    let mut oldest: Option<String> = None;
    let mut at_oldest: Vec<String> = Vec::new();
    for message in page.value {
        if ceiling.seen.contains(&message.id) {
            continue;
        }
        fresh += 1;
        if let Some(date) = message.sent_date_time.as_deref().and_then(utc) {
            match oldest.as_deref().map(|oldest| date.as_str().cmp(oldest)) {
                None | Some(Ordering::Less) => {
                    oldest = Some(date);
                    at_oldest = vec![message.id.clone()];
                }
                Some(Ordering::Equal) => at_oldest.push(message.id.clone()),
                Some(Ordering::Greater) => (),
            }
        }
        named(message, scope, &mut items);
    }

    if !page.more {
        return (items, None);
    }
    let next = match oldest {
        Some(oldest) if fresh > 0 => {
            // NOTE: the ones listed at that second on the pages before
            // stay listed, when the ceiling did not move.
            let mut seen = at_oldest;
            if ceiling.inclusive && ceiling.until.as_deref() == Some(oldest.as_str()) {
                seen.extend(ceiling.seen);
            }
            Some(Ceiling {
                until: Some(oldest),
                inclusive: true,
                seen,
            })
        }
        // NOTE: a whole page of one second listed already (over a page
        // that second, or Graph reordered it): on below it, never by
        // offset; the delta's first pass names what this misses.
        _ if ceiling.inclusive && fresh == 0 => Some(Ceiling {
            until: ceiling.until,
            ..Default::default()
        }),
        // NOTE: a page of undated messages alone, which no ceiling
        // resumes below; the delta's first pass names the rest.
        _ => None,
    };
    (items, next)
}

/// One page of a band round ([`next_ceiling`]), every page narrowed (SYNC
/// §4): the `sentDateTime` filter misses an undated message and one it does
/// not date as `Date` does, so the last page hands the folder's every id,
/// read by `enumerate`.
fn band_round_page(
    ceiling: Ceiling,
    page: MessagesPage,
    scope: &Scope,
    enumerate: impl FnOnce() -> Result<Vec<String>, BridgeError>,
) -> Result<MailPage, BridgeError> {
    let (items, next) = next_ceiling(ceiling, page, scope);
    let Some(next) = next else {
        let ids = enumerate()?;
        return Ok(MailPage::round(items, None, None).narrowed(true, Some(ids)));
    };
    let cursor = to_string(&next).map_err(|err| err.to_string())?;
    Ok(MailPage::round(items, Some(format!("{BAND_CURSOR}{cursor}")), None).narrowed(true, None))
}

/// One page of the unfiltered delta's first pass as a round page: the next
/// link the cursor, the last page's delta link the checkpoint.
///
/// A row is kept by its `sentDateTime` ([`changes`]), so under a bounded
/// scope every page is narrowed (SYNC §4) and the last hands the folder's
/// every id, read by `enumerate`.
fn delta_round_page(
    page: MsgraphMessageDeltaResponse,
    scope: &Scope,
    enumerate: impl FnOnce() -> Result<Vec<String>, BridgeError>,
) -> Result<MailPage, BridgeError> {
    let mut items = Vec::new();
    let mut vanished = Vec::new();
    changes(page.value, scope, &mut items, &mut vanished);
    let narrowed = scope.since.is_some() || scope.until.is_some();
    let mut reply = match (page.next_link, page.delta_link) {
        (Some(next), _) => MailPage::round(items, Some(format!("{DELTA_CURSOR}{next}")), None)
            .narrowed(narrowed, None),
        (None, Some(link)) => {
            let ids = match narrowed {
                true => Some(enumerate()?),
                false => None,
            };
            MailPage::round(items, None, Some(format!("{DELTA_CHECKPOINT}{link}")))
                .narrowed(narrowed, ids)
        }
        (None, None) => return Err("Graph delta page with no link".into()),
    };
    reply.vanished = vanished;
    Ok(reply)
}

/// Every id a folder holds, its pages listed by `list` from their `$skip`
/// ([`None`] for the first), until one comes empty or with no next link.
fn enumerate_ids(
    mut list: impl FnMut(Option<u32>) -> Result<MsgraphMessageListResponse, BridgeError>,
) -> Result<Vec<String>, BridgeError> {
    let mut ids = Vec::new();
    loop {
        let skip = (!ids.is_empty()).then_some(ids.len() as u32);
        let page = list(skip)?;
        let more = page.next_link.is_some() && !page.value.is_empty();
        ids.extend(page.value.into_iter().map(|message| message.id));
        if !more {
            return Ok(ids);
        }
    }
}

/// One reply of a `$batch` of reads by id, as the read takes it.
#[derive(Debug)]
enum Item {
    /// The message read.
    Read(Box<MsgraphMessage>),
    /// Gone since it was named (404).
    Gone,
    /// Not served by the batch: read again alone, where the transport
    /// rides out throttling.
    Again,
}

/// How one reply of a `$batch` of reads by id is taken.
fn batch_item(reply: MsgraphBatchResponse) -> Item {
    match reply.status {
        404 => Item::Gone,
        200..300 => match reply.parse::<MsgraphMessage>() {
            Ok(message) => Item::Read(Box::new(message)),
            Err(_) => Item::Again,
        },
        _ => Item::Again,
    }
}

/// What one delta page says of the folder: a removal goes whatever the
/// date, a message whose `sentDateTime` lies out of the scope is dropped,
/// and one in scope is listed by id and markers alone.
fn changes(
    rows: Vec<MsgraphMessageDelta>,
    scope: &Scope,
    items: &mut Vec<Named>,
    vanished: &mut Vec<String>,
) {
    for row in rows {
        if row.removed.is_some() {
            vanished.push(row.message.id);
            continue;
        }
        let date = row.message.sent_date_time.as_deref().and_then(utc);
        if !scope.contains(date.as_deref()) {
            continue;
        }
        let marks = marks(&row.message);
        let id = row.message.id;
        items.push(Named::unnamed(id.clone(), marks).with_server_object_id(id));
    }
}

/// The address one message is read at by id: the summary `$select` and
/// its `$expand`, percent-encoded.
fn message_url(id: &str) -> Result<Url, BridgeError> {
    let mut url = graph_url(&format!("me/messages/{id}"))?;
    url.query_pairs_mut()
        .append_pair("$select", MESSAGE_SELECT)
        .append_pair("$expand", MESSAGE_EXPAND);
    Ok(url)
}

/// The markers of one Graph message, named the IMAP way.
fn marks(message: &MsgraphMessage) -> Vec<String> {
    let flagged = message
        .flag
        .as_ref()
        .and_then(|flag| flag.flag_status.as_ref())
        .is_some_and(|status| *status == MsgraphFlagStatus::Flagged);
    flags(message.is_read.unwrap_or(false), false, flagged)
}

/// One Graph message, named by the summary its `$select` read, when its
/// `Date` falls in the scope.
fn named(message: MsgraphMessage, scope: &Scope, items: &mut Vec<Named>) {
    let summary = graph_summary(&message);
    if !scope.contains(summary.date.as_deref()) {
        return;
    }
    let flags = marks(&message);
    let id = message.id;
    items.push(Named::new(id.clone(), flags, summary).with_server_object_id(id));
}

/// The header fields a summary reads, among those a row lists.
const SUMMARY_FIELDS: [&str; 9] = [
    "Message-ID",
    "In-Reply-To",
    "Subject",
    "From",
    "To",
    "Cc",
    "Bcc",
    "Date",
    "Content-Type",
];

/// The Annex A summary of one Graph message, read off its `$select`.
///
/// A row listing its header fields is named off them, each from its first
/// entry, by the derivation a body is read with (pimdir STORAGE Annex
/// A.1). A row listing none is named from `internetMessageId`, read as a
/// `Message-ID` field is, and from what Graph decodes, the subject taken
/// as Graph serves it (never decoded again) and the date `sentDateTime`,
/// never the reception. Either way the attachment mark is
/// Graph's own `hasAttachments` and the size the MAPI one
/// [`MESSAGE_EXPAND`] asks for, the only property it expands.
fn graph_summary(message: &MsgraphMessage) -> PimdirMailSummary {
    let size = message
        .single_value_extended_properties
        .first()
        .and_then(|size| size.value.trim().parse().ok());

    let fields = &message.internet_message_headers;
    if !fields.is_empty() {
        let mut header = String::new();
        for name in SUMMARY_FIELDS {
            let stated = fields
                .iter()
                .find(|field| field.name.eq_ignore_ascii_case(name));
            if let Some(field) = stated {
                header.push_str(&format!("{name}: {}\r\n", field.value));
            }
        }
        header.push_str("\r\n");

        return match derive_meta(header.as_bytes(), size, message.has_attachments).summary {
            Some(PimdirSummary::Mail(summary)) => summary,
            _ => PimdirMailSummary::default(),
        };
    }

    let from: Vec<PimdirAddress> = message.from.iter().filter_map(address).collect();
    let first = from.first().cloned();

    PimdirMailSummary {
        message_id: message.internet_message_id.as_deref().and_then(message_id),
        in_reply_to: Vec::new(),
        subject: message
            .subject
            .as_deref()
            .map(|subject| subject.trim_matches([' ', '\t']).to_string())
            .unwrap_or_default(),
        sender: first.as_ref().map(|address| address.address.clone()),
        sender_name: first.and_then(|address| address.name),
        date: message.sent_date_time.as_deref().and_then(utc),
        size,
        attachment: message.has_attachments,
        invitation: None,
        from,
        to: addresses(&message.to_recipients),
        cc: addresses(&message.cc_recipients),
        bcc: Vec::new(),
    }
}

/// The addresses of a recipient list, none when Graph sent no list.
fn addresses(recipients: &MsgraphField<Vec<MsgraphRecipient>>) -> Vec<PimdirAddress> {
    let recipients = recipients
        .as_option()
        .map(Vec::as_slice)
        .unwrap_or_default();
    recipients.iter().filter_map(address).collect()
}

/// One Graph recipient as Annex A.6 stores an address.
fn address(recipient: &MsgraphRecipient) -> Option<PimdirAddress> {
    let address = recipient.email_address.address.as_deref()?;
    let address = PimdirAddress::canonical(address);
    if address.is_empty() {
        return None;
    }
    let name = recipient
        .email_address
        .name
        .as_deref()
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .map(String::from);
    Some(PimdirAddress { address, name })
}

/// The `permanentDelete` action on one message (Graph v1.0).
fn permanent_delete_url(id: &str) -> Result<Url, BridgeError> {
    parse_graph_url(&format!(
        "{MSGRAPH_API_BASE}me/messages/{id}/permanentDelete"
    ))
}

/// The most declared bytes one `$batch` of bodies asks for.
pub const BATCH_BYTES: u64 = 4 * 1024 * 1024;

/// A message declared larger than this is read alone, by a plain GET.
pub const ALONE_BYTES: u64 = 1024 * 1024;

/// What a read of some bodies brought ([`Msgraph::read_sources`]).
#[derive(Debug, Default, Eq, PartialEq)]
pub struct GraphSources {
    /// The bodies read, each written to its file.
    pub fetched: Vec<GraphFetched>,
    /// The ids gone since they were listed (404).
    pub gone: Vec<String>,
}

/// One body read whole into a file.
#[derive(Debug, Eq, PartialEq)]
pub struct GraphFetched {
    /// The message's Graph id.
    pub id: String,
    /// The file its bytes were written to.
    pub path: PathBuf,
    /// How many bytes were written.
    pub size: usize,
}

/// One item of a `$batch` of `$value` GETs, as the read sorts it.
#[derive(Debug, Eq, PartialEq)]
pub enum Inner {
    /// The message's bytes.
    Body(Vec<u8>),
    /// A 2xx whose body is not a base64 string: read alone.
    Undecoded,
    /// Gone (404).
    Gone,
    /// Throttled (429), with the seconds its `Retry-After` names.
    Throttled(Option<u64>),
    /// Any other failure.
    Failed(String),
}

/// Graph bodies: messages read whole into files.
impl<H: Host> Msgraph<'_, H> {
    /// Some messages read whole into files of `dir`: their sizes first,
    /// 20 to a `$batch`, then their bodies batched by them
    /// ([`Self::read_sources`]).
    pub fn sources(&mut self, ids: &[String], dir: &Path) -> Result<GraphSources, BridgeError> {
        let sizes = match self.sizes(ids) {
            Ok(sizes) => sizes,
            Err(err) => match batch_failure(&err) {
                Failure::Fail => return Err(err),
                Failure::Skip => {
                    warn!("graph sizes not read: {err}");
                    HashMap::new()
                }
            },
        };
        let wanted: Vec<(String, Option<u64>)> = ids
            .iter()
            .map(|id| (id.clone(), sizes.get(id).copied()))
            .collect();
        self.read_sources(&wanted, dir)
    }

    /// Reads some messages whole into files of `dir`, by `$batch` calls.
    ///
    /// At most 20 `$value` GETs and [`BATCH_BYTES`] declared a call; one past
    /// [`ALONE_BYTES`] or sizeless is read alone. Throttled twice or failed: no
    /// file; gone (404), [`GraphSources::gone`]. An expired token fails it.
    fn read_sources(
        &mut self,
        wanted: &[(String, Option<u64>)],
        dir: &Path,
    ) -> Result<GraphSources, BridgeError> {
        let (mut batches, mut alone) = plan_batches(wanted);
        let mut gone = Vec::new();
        let mut fetched = Vec::with_capacity(wanted.len());
        let mut throttled = HashSet::new();
        while let Some(batch) = batches.pop_front() {
            let answers = match self.batch_sources(&batch) {
                Ok(answers) => answers,
                Err(err) => match batch_failure(&err) {
                    Failure::Fail => return Err(err),
                    Failure::Skip => {
                        warn!("graph batch of {} bodies failed: {err}", batch.len());
                        continue;
                    }
                },
            };

            let taken = take_answers(answers, &mut throttled);
            for (id, source) in taken.bodies {
                fetched.push(written(dir, id, &source)?);
            }
            alone.extend(taken.alone);
            gone.extend(taken.gone);
            if !taken.again.is_empty() {
                let delay = Duration::from_secs(taken.wait).min(WAIT_BUDGET);
                debug!(
                    "graph batch: {} throttled, waiting {delay:?}",
                    taken.again.len()
                );
                if let Err(err) = self.client.host.sleep(delay) {
                    debug!("graph batch: wait cut short ({err})");
                    return Ok(GraphSources { fetched, gone });
                }
                batches.push_front(taken.again);
            }
        }

        for id in alone {
            match self.read_source(&id) {
                Ok(source) => fetched.push(written(dir, id, &source)?),
                Err(err) if err.status == Some(401) => return Err(err),
                Err(err) if err.status == Some(404) => gone.push(id),
                Err(err) => warn!("body of {id} not read: {err}"),
            }
        }
        Ok(GraphSources { fetched, gone })
    }

    /// Sends one `$batch` of GETs at `urls`, each answer by its index.
    fn send_batch(&mut self, urls: &[Url]) -> Result<Vec<MsgraphBatchResponse>, BridgeError> {
        let requests: Vec<MsgraphBatchRequest> = urls
            .iter()
            .enumerate()
            .map(|(index, url)| MsgraphBatchRequest {
                id: index.to_string(),
                method: String::from("GET"),
                url: relative(url),
                ..Default::default()
            })
            .collect();
        let auth = self.auth();
        let coroutine = msgraph_batch(IO, &auth, &requests);
        Ok(self.run(coroutine)?.responses)
    }

    /// One `$batch` of `$value` GETs, each answer by its id.
    fn batch_sources(&mut self, ids: &[String]) -> Result<Vec<(String, Inner)>, BridgeError> {
        let urls = ids
            .iter()
            .map(|id| graph_url(&format!("me/messages/{id}/$value")))
            .collect::<Result<Vec<_>, _>>()?;
        let mut answers = Vec::with_capacity(ids.len());
        for reply in self.send_batch(&urls)? {
            let Some(id) = reply.id.parse::<usize>().ok().and_then(|at| ids.get(at)) else {
                continue;
            };
            answers.push((id.clone(), inner(reply)));
        }
        Ok(answers)
    }

    /// One message's bytes, by a plain GET.
    fn read_source(&mut self, id: &str) -> Result<Vec<u8>, BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_message_get_raw(IO, &auth, "me", id);
        self.run(coroutine)
    }

    /// The MAPI size Graph states for each of `ids` (20 to a `$batch`),
    /// those it states none for left out.
    fn sizes(&mut self, ids: &[String]) -> Result<HashMap<String, u64>, BridgeError> {
        let mut sizes = HashMap::with_capacity(ids.len());
        for chunk in ids.chunks(MSGRAPH_BATCH_MAX_REQUESTS) {
            let urls = chunk
                .iter()
                .map(|id| {
                    let mut url = graph_url(&format!("me/messages/{id}"))?;
                    url.query_pairs_mut()
                        .append_pair("$select", "id")
                        .append_pair("$expand", MESSAGE_EXPAND);
                    Ok(url)
                })
                .collect::<Result<Vec<_>, BridgeError>>()?;
            for reply in self.send_batch(&urls)? {
                let Some(id) = reply.id.parse::<usize>().ok().and_then(|at| chunk.get(at)) else {
                    continue;
                };
                let size = reply.parse::<MsgraphMessage>().ok().and_then(|message| {
                    message
                        .single_value_extended_properties
                        .first()
                        .and_then(|size| size.value.trim().parse().ok())
                });
                if let Some(size) = size {
                    sizes.insert(id.clone(), size);
                }
            }
        }
        Ok(sizes)
    }
}

/// The `/messages` parameters of a band page: its `filter`, `top` at most,
/// newest `sentDateTime` first, with the summary `$select` and the size
/// `$expand`.
fn band_params(filter: Option<&str>, top: u32) -> MsgraphMessageListParams<'_> {
    MsgraphMessageListParams {
        top: Some(top),
        select: Some(MESSAGE_SELECT),
        expand: Some(MESSAGE_EXPAND),
        filter,
        orderby: Some("sentDateTime desc"),
        ..Default::default()
    }
}

/// What a failed `$batch` does to a read ([`batch_failure`]).
#[derive(Debug, Eq, PartialEq)]
enum Failure {
    /// An expired token: the read fails.
    Fail,
    /// Any other failure: the batch is skipped.
    Skip,
}

/// What a `$batch` failing with `err` does to a read of bodies or sizes.
fn batch_failure(err: &BridgeError) -> Failure {
    match err.status {
        Some(401) => Failure::Fail,
        _ => Failure::Skip,
    }
}

/// The `$batch` calls of a read of `wanted` bodies by their declared
/// sizes, and the ids read alone: at most 20 GETs and [`BATCH_BYTES`]
/// declared a call, one past [`ALONE_BYTES`] or sizeless alone.
fn plan_batches(wanted: &[(String, Option<u64>)]) -> (VecDeque<Vec<String>>, Vec<String>) {
    let mut alone = Vec::new();
    let mut batches: VecDeque<Vec<String>> = VecDeque::new();
    let mut bytes = 0;
    for (id, size) in wanted {
        let Some(size) = size.filter(|size| *size <= ALONE_BYTES) else {
            alone.push(id.clone());
            continue;
        };
        match batches.back_mut() {
            Some(batch)
                if batch.len() < MSGRAPH_BATCH_MAX_REQUESTS && bytes + size <= BATCH_BYTES =>
            {
                batch.push(id.clone());
                bytes += size;
            }
            _ => {
                batches.push_back(vec![id.clone()]);
                bytes = size;
            }
        }
    }
    (batches, alone)
}

/// The answers of one `$batch` of bodies, sorted ([`take_answers`]).
#[derive(Debug, Default, Eq, PartialEq)]
struct Taken {
    /// The bodies read, by id.
    bodies: Vec<(String, Vec<u8>)>,
    /// The ids to read alone.
    alone: Vec<String>,
    /// The ids gone (404).
    gone: Vec<String>,
    /// The ids throttled the first time, batched again.
    again: Vec<String>,
    /// The seconds to wait before, the longest `Retry-After` (1 unnamed).
    wait: u64,
}

/// Sorts the answers of one `$batch` of bodies: an id throttled a second
/// time (one `throttled` holds) or failed is dropped with a warning.
fn take_answers(answers: Vec<(String, Inner)>, throttled: &mut HashSet<String>) -> Taken {
    let mut taken = Taken::default();
    for (id, inner) in answers {
        match inner {
            Inner::Body(source) => taken.bodies.push((id, source)),
            Inner::Undecoded => taken.alone.push(id),
            Inner::Gone => taken.gone.push(id),
            Inner::Throttled(after) if throttled.insert(id.clone()) => {
                taken.wait = taken.wait.max(after.unwrap_or(1));
                taken.again.push(id);
            }
            Inner::Throttled(_) => warn!("body of {id} throttled twice"),
            Inner::Failed(reason) => warn!("body of {id} not read: {reason}"),
        }
    }
    taken
}

/// Writes one message's bytes to its file of `dir`.
fn written(dir: &Path, id: String, source: &[u8]) -> Result<GraphFetched, BridgeError> {
    let path = source_path(dir, &id);
    fs::write(&path, source).map_err(|err| format!("Could not write `{id}`: {err}"))?;
    Ok(GraphFetched {
        id,
        path,
        size: source.len(),
    })
}

/// How one inner answer of a `$batch` of `$value` GETs reads.
fn inner(reply: MsgraphBatchResponse) -> Inner {
    match reply.status {
        404 => Inner::Gone,
        429 => Inner::Throttled(reply.retry_after()),
        200..300 => match reply.bytes() {
            Ok(bytes) => Inner::Body(bytes),
            Err(_) => Inner::Undecoded,
        },
        status => Inner::Failed(format!("HTTP {status}")),
    }
}

#[cfg(test)]
mod tests;
