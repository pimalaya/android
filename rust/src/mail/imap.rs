//! # IMAP
//!
//! The IMAP session [`super::session`] holds: the mailbox list, listing
//! pages, whole messages and the verbs a push carries out on one.
//!
//! The state outlives the call that opened it ([`ImapState`]), so a pass
//! logs in once and every verb after it is a command: what makes a
//! per-mailbox listing affordable.
//!
//! A delta is a QRESYNC `SELECT` from the `(UIDVALIDITY, HIGHESTMODSEQ)`
//! checkpoint: the UIDs whose markers moved are read for their headers in
//! the same pass, the gone ones named. Without QRESYNC, or past a rebuilt
//! handle space, a round's first page answers, taken as the round it is.
//!
//! A round lists the scope newest first, [`IMAP_PAGE`] UIDs a page: `UID
//! SEARCH` once per session (a day of margin past each bound), then each
//! page's headers by `UID FETCH`. Its cursor is the lowest UID reached,
//! refused once the UIDVALIDITY moved, for the engine to restart.
pub mod body;
mod floor;
mod relocate;

use core::{
    error::Error,
    fmt::Display,
    mem,
    num::{NonZeroU32, NonZeroU64},
    pin::pin,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

use io_free::{
    buffer::{Handle, HostBuffers, ReadBufferNone, ReadBuffers},
    io::Io,
    pump::{Pump, PumpState},
    run::Run,
};
use io_imap::{
    client::{ImapBodyRun, ImapRun, ImapSession as ImapCommands, error::ImapClientError},
    rfc3501::{
        append::ImapMessageAppendOptions,
        copy::{ImapCopyUid, ImapMessageCopyOptions},
        examine::{ExamineData, ImapMailboxExamineOptions},
        fetch::{ImapMessageFetchError, ImapMessageFetchOptions},
        fetch_stream_batch::{
            ImapMessageFetchStreamBatchError, ImapMessageFetchStreamBatchOptions,
        },
        search::ImapMessageSearchOptions,
        select::ImapMailboxSelectOptions,
        store::{ImapMessageStoreOptions, imap_message_store_silent},
    },
    rfc5256::sort::{ImapMessageSortError, ImapMessageSortOptions},
    rfc6851::r#move::ImapMessageMoveOptions,
    sasl::{
        auth_plain::{ImapAuthPlainError, ImapAuthPlainOptions, imap_auth_plain},
        auth_xoauth2::{ImapAuthXoauth2Error, ImapAuthXoauth2Options, imap_auth_xoauth2},
    },
    send::{IMAP_MAX_MESSAGE_LEN, ImapCommandOutput, ImapStatusError},
    types::{
        IntoStatic,
        command::SelectParameter,
        core::{AString, Atom, Vec1},
        datetime::NaiveDate,
        extensions::{
            enable::CapabilityEnable,
            sort::{SortCriterion, SortKey},
        },
        fetch::{MacroOrMessageDataItemNames, MessageDataItem, MessageDataItemName, Section},
        flag::{Flag, FlagFetch, FlagNameAttribute, StoreType},
        mailbox::{ListMailbox, Mailbox},
        response::{Capability, Code, StatusKind},
        search::SearchKey,
        sequence::SequenceSet,
    },
};
use io_pimdir::summary::{
    PimdirSummary,
    mail::{PimdirMailSummary, derive_meta},
};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use log::{debug, warn};
use url::Url;

use crate::{
    app::AppWithBuffers,
    client::{Auth, Client, Host, trust::require_tls, url_user},
    error::{BridgeError, chain, host_failure},
    mail::{
        self, Mailbox as MailboxEntry,
        imap::{
            body::BodyFiles,
            floor::{Dated, FloorAsk, FloorRead, FloorStep, imap_floor},
            relocate::{ImapOpened, ImapRelocate, imap_relocate},
        },
        listing::{
            Floor, IMAP_PAGE, Listing, MailPage, MailRequest, Named, SENT_MARGIN_DAYS, Scope,
        },
        source_path,
    },
};

/// The size the read buffer starts at, in octets.
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// io-imap's ceiling on one response, 100 MiB per message.
const MAX_MESSAGE_SIZE: u32 = IMAP_MAX_MESSAGE_LEN as u32;

/// How far below its ceiling a sorted floor looks, widened until its chunk
/// is full: 90 days, a year, then all mail.
const SORT_WINDOWS_DAYS: [Option<i64>; 3] = [Some(90), Some(365), None];

/// How many times an unsorted floor doubles its sample of the newest UIDs
/// past the first chunk: 50, 100, 200, 400 then 800 header reads at most.
const SAMPLE_WIDENINGS: usize = 4;

/// The seconds of a UTC day.
const SECONDS_A_DAY: i64 = 86_400;

/// The status of a mailbox the server refused to open, as an HTTP 404.
///
/// RFC 3501 6.3.1 answers `NO` to `EXAMINE` or `SELECT` for a mailbox
/// missing or inaccessible (Gmail's `Unknown Mailbox`, Exchange's `doesn't
/// exist`, RFC 5530's `[NONEXISTENT]`), the connection standing.
const MAILBOX_REFUSED: u16 = 404;

/// The most messages one streamed body fetch reads.
const BODY_BATCH: usize = 50;

/// About how many bytes one streamed body fetch reads, by the sizes the
/// server declares; a message past it is read alone.
const BODY_BATCH_BYTES: u64 = 12 * 1024 * 1024;

/// The header fields a listing reads off every message: what Annex A's
/// summary and addresses are derived from, `Content-Type` for the
/// attachment mark read without the body.
const HEADER_FIELDS: [&str; 9] = [
    "DATE",
    "FROM",
    "TO",
    "CC",
    "BCC",
    "SUBJECT",
    "MESSAGE-ID",
    "IN-REPLY-TO",
    "CONTENT-TYPE",
];

/// Everything about an IMAP session that outlives one native call.
///
/// Handed back with a fresh [`Client`] each call: the socket reused
/// without it would replay a greeting already answered, blocking until the
/// read times out. No JNI reference: the JVM invalidates those on return.
pub struct ImapState {
    /// The octets read past the last answer, the next command's, and the
    /// mark io-free sets on the stream when a command is cut off.
    buffers: ReadBuffers,
    /// The stream the commands run on, lost once one lost it.
    ///
    /// Its handle is the first stream each call's net module opens, so
    /// every call finds it at `Handle(0)`, its mark included.
    commands: ImapCommands,
    url: String,
    /// What the server says it can do, read once at authentication.
    ///
    /// The write verbs' fallbacks are not equivalent: COPY plus a marker
    /// for MOVE (RFC 6851) is two commands and a half, and EXPUNGE without
    /// UIDPLUS (RFC 4315) would take messages nobody here deleted.
    capabilities: Vec<Capability<'static>>,
    /// The mailbox selected on this connection, and how ([`Access`]).
    ///
    /// A run of commands on one mailbox selects once. Every path that
    /// selects records it, so a skipped select is one that happened.
    selected: Option<(String, Access)>,
    /// What was read of the mailbox last examined, while it has not
    /// moved ([`Cache`]).
    cache: Option<Cache>,
    /// Whether an answer was left part unread on the connection, or the
    /// wire failed under it, which is then dropped and opened again before
    /// its next command ([`Self::stale`]).
    out_of_step: bool,
    /// Whether the server names no UID on a batched body's FETCH line, so
    /// bodies are read one message after another.
    alone: bool,
}

/// What was read of one mailbox, kept while its UIDVALIDITY and stamp
/// hold: the UIDs a `UID SEARCH` or `UID SORT` found per scope, so a
/// round's pages walk them down without searching again, and the header
/// fields a floor read, so the round after it reads them no more.
struct Cache {
    mailbox: String,
    validity: u32,
    /// UIDNEXT, HIGHESTMODSEQ and EXISTS at its EXAMINE: a message in,
    /// out or remarked moves one of them.
    stamp: (Option<u32>, Option<u64>, Option<u32>),
    searched: HashMap<String, Vec<u32>>,
    /// Kept only where the server reports a HIGHESTMODSEQ: without one,
    /// a marker moving moves nothing in the stamp.
    headers: HashMap<u32, Header>,
}

/// What a listing reads of one message: its markers, the summary its
/// header fields derive, and when the server received it.
#[derive(Clone)]
struct Header {
    flags: Vec<String>,
    summary: PimdirMailSummary,
    received: Option<Timestamp>,
}

/// How a mailbox was opened, since the two are not interchangeable.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Access {
    /// EXAMINE: read-only, and it must not clear anyone's `\Recent`.
    Read,
    /// SELECT: what a STORE or a MOVE needs.
    Write,
}

impl ImapState {
    /// The state of a connection nothing has authenticated yet.
    fn new(url: &Url) -> Self {
        Self {
            buffers: ReadBuffers::new(READ_BUFFER_SIZE, 2 * IMAP_MAX_MESSAGE_LEN),
            commands: ImapCommands::new(Handle(0)),
            url: url.to_string(),
            capabilities: Vec::new(),
            selected: None,
            cache: None,
            out_of_step: false,
            alone: false,
        }
    }

    /// Whether the connection must open again before its next command: an
    /// answer left part unread or a failed wire ([`Self::out_of_step`]), or
    /// a command cut off on it, its stream marked in the read buffers.
    fn stale(&self) -> bool {
        self.out_of_step || self.buffers.out_of_step(self.commands.handle)
    }

    /// Whether the server expunges one message alone ([`disposal`]).
    pub fn expunges_one(&self) -> bool {
        disposal(&self.capabilities) == Disposal::Expunge
    }

    /// Keeps what was read of `mailbox` while its EXAMINE says it has not
    /// moved since, and starts afresh otherwise: another mailbox, another
    /// UIDVALIDITY, a message in, out or remarked.
    fn observe(&mut self, mailbox: &str, data: &ExamineData) {
        observe(&mut self.cache, mailbox, data);
    }

    /// The cache of `mailbox` under `validity`, when it holds one.
    fn cache_of(&mut self, mailbox: &str, validity: u32) -> Option<&mut Cache> {
        self.cache
            .as_mut()
            .filter(|cache| cache.mailbox == mailbox && cache.validity == validity)
    }

    /// The state of the connection opened again on `url`: nothing signed
    /// in, selected nor cached, its read buffers built anew, and whether
    /// bodies are read one message after another ([`Self::alone`]) kept.
    fn reopened(&self, url: &Url) -> Self {
        let mut state = Self::new(url);
        state.alone = self.alone;
        state
    }

    /// Whether the server advertises SORT (RFC 5256).
    fn sorts(&self) -> bool {
        self.capabilities
            .iter()
            .any(|capability| matches!(capability, Capability::Sort(_)))
    }
}

/// [`ImapState::observe`] over the cache alone.
fn observe(cache: &mut Option<Cache>, mailbox: &str, data: &ExamineData) {
    let validity = data.uid_validity.map(NonZeroU32::get).unwrap_or(0);
    let stamp = (
        data.uid_next.map(NonZeroU32::get),
        data.highest_mod_seq.filter(|modseq| *modseq > 0),
        data.exists,
    );
    let holds = cache.as_ref().is_some_and(|cache| {
        cache.mailbox == mailbox
            && cache.validity == validity
            && cache.stamp == stamp
            && cache.stamp.1.is_some()
    });
    if holds {
        return;
    }
    // NOTE: without a HIGHESTMODSEQ, the searches stand while the
    // UIDs do, and the header fields go with every EXAMINE.
    let same = cache.as_ref().is_some_and(|cache| {
        cache.mailbox == mailbox && cache.validity == validity && cache.stamp == stamp
    });
    match (same, cache.as_mut()) {
        (true, Some(kept)) => kept.headers.clear(),
        _ => {
            *cache = Some(Cache {
                mailbox: mailbox.to_string(),
                validity,
                stamp,
                searched: HashMap::new(),
                headers: HashMap::new(),
            })
        }
    }
}

/// One session bound to one native call: the state that outlives the
/// call, and the transport that does not.
pub struct ImapSession<'a, H> {
    client: &'a mut Client<H>,
    state: &'a mut ImapState,
    /// The credential the connection signs in with again once out of
    /// step ([`Self::reopen`]), none for a session that cannot.
    auth: Option<Auth<'a>>,
}

impl<'a, H: Host> ImapSession<'a, H> {
    /// Binds a held session to the call that is about to use it.
    pub fn bind(client: &'a mut Client<H>, state: &'a mut ImapState) -> Self {
        Self {
            client,
            state,
            auth: None,
        }
    }

    /// [`Self::bind`], signing in with `auth` whenever the connection
    /// opens again: first of all when an answer was left part unread on
    /// it or a command cut off ([`ImapState::stale`]), so no command reads
    /// another's lines.
    pub fn signed(
        client: &'a mut Client<H>,
        state: &'a mut ImapState,
        auth: Auth<'a>,
    ) -> Result<Self, BridgeError> {
        let mut session = Self {
            client,
            state,
            auth: Some(auth),
        };
        if session.state.stale() {
            session.reopen()?;
        }
        Ok(session)
    }

    /// Drops the connection, an answer left part unread on it, and opens
    /// it again signed in, nothing selected, its read buffers built anew;
    /// with no credential to sign in with, the next [`Self::signed`] does.
    fn reopen(&mut self) -> Result<(), BridgeError> {
        debug!("imap connection out of step, opening it again");
        self.client.reset(&self.state.url);
        let url = Url::parse(&self.state.url).map_err(|err| err.to_string())?;
        *self.state = self.state.reopened(&url);

        let Some(auth) = self.auth else {
            self.state.out_of_step = true;
            return Err("The IMAP connection left an answer unread, it opens again".into());
        };
        let connected = self.connect(&auth);
        if connected.is_err() {
            self.state.out_of_step = true;
        }
        connected
    }

    /// Runs a command to completion on the catalogue, over the [`Client`]'s
    /// stream for this URL, its failure read as its chain of messages.
    fn run<T, E>(
        &mut self,
        command: impl FnOnce(&mut AppWithBuffers<'_, '_>, &mut ImapCommands) -> Result<T, E>,
    ) -> Result<T, BridgeError>
    where
        E: Error + AnswerFailure + 'static,
    {
        self.attempt(command)?.map_err(|err| chain(&err).into())
    }

    /// [`Self::run`], the server's answer kept apart from the wire's
    /// failure, so a refusal can be told from a dead connection.
    ///
    /// A connection an earlier command left out of step opens again
    /// first ([`ImapState::stale`]); this one leaves it so when it fails
    /// before its answer was read to its end ([`AnswerFailure::left_unread`])
    /// or the wire fails, and io-free marks it so when it is cut off.
    fn attempt<T, E>(
        &mut self,
        command: impl FnOnce(&mut AppWithBuffers<'_, '_>, &mut ImapCommands) -> Result<T, E>,
    ) -> Result<Result<T, E>, BridgeError>
    where
        E: Error + AnswerFailure + 'static,
    {
        if self.state.stale() {
            self.reopen()?;
        }

        let output = self.on_app(None, command);

        if let Err(err) = &output {
            if leaves_out_of_step(err) {
                self.state.out_of_step = true;
            }
            if let Some(wire) = host_failure(err) {
                return Err(wire.clone());
            }
        }
        Ok(output)
    }

    /// [`Self::run`] for a write: a `NO` refusing the change as it stands
    /// ([`refuses_as_it_stands`]) fails it [`BridgeError::refused`].
    fn write<T, E>(
        &mut self,
        command: impl FnOnce(&mut AppWithBuffers<'_, '_>, &mut ImapCommands) -> Result<T, E>,
    ) -> Result<T, BridgeError>
    where
        E: Error + WriteFailure + AnswerFailure + 'static,
    {
        self.attempt(command)?.map_err(|err| BridgeError {
            message: chain(&err),
            refused: err.no().is_some_and(refuses_as_it_stands),
            ..Default::default()
        })
    }

    /// Runs `command` on a catalogue over the [`Client`] and the state that
    /// outlives the call: the session's read buffers, borrowed, and its
    /// stream, opened on its URL; bodies written into `files`, which a
    /// batch alone hands.
    ///
    /// Nothing of the session moves into the `App`: a panic cutting the
    /// command off marks the stream out of step in the session's buffers,
    /// where the next command finds it ([`ImapState::stale`]).
    fn on_app<T>(
        &mut self,
        files: Option<&mut BodyFiles>,
        command: impl FnOnce(&mut AppWithBuffers<'_, '_>, &mut ImapCommands) -> T,
    ) -> T {
        let ImapState {
            buffers,
            commands,
            url,
            ..
        } = &mut *self.state;

        self.client.app(|app| {
            if let Some(files) = &files {
                app.modules.body.sink.dir = files.dir.clone();
            }
            commands.handle = app.modules.net.open(url, false);

            let output = command(&mut app.with_buffers(buffers), commands);

            if let Some(files) = files {
                *files = mem::take(&mut app.modules.body.sink);
            }
            output
        })
    }

    /// Consumes the greeting, then authenticates.
    ///
    /// AUTHENTICATE PLAIN for a password: LOGIN would be a second code path for
    /// no provider this app onboards. A token takes XOAUTH2 as the user the URL
    /// names, which Google and Microsoft accept, the latter nothing else.
    pub fn connect(&mut self, auth: &Auth) -> Result<(), BridgeError> {
        // NOTE: the bridge speaks no IMAP STARTTLS, so a plain imap:// URL
        // could only ever sign in in clear.
        require_tls(&self.state.url)?;

        self.run(|app, imap| app.imap_greeting_get(imap))?;

        self.state.capabilities = match *auth {
            Auth::Bearer(token) => {
                let user = url_user(&self.state.url)?;
                // NOTE: a refused token is the 401 of the HTTP backends,
                // which is what the caller renews an access token on, an
                // hour being all a provider's token lasts.
                let options = ImapAuthXoauth2Options {
                    initial_request: false,
                    ensure_capabilities: true,
                    auto_id: None,
                };
                self.run(|app, imap| {
                    let at = imap.handle;
                    app.run(|io| imap_auth_xoauth2(io, at, &user, token, options))
                })
                .map_err(|err| BridgeError {
                    message: err.message,
                    status: Some(401),
                    ..Default::default()
                })?
            }
            Auth::Basic { login, password } => {
                // NOTE: past the greeting, a failed login is the server
                // refusing the password, reported as the 401 of the HTTP
                // backends so the setup can say which domain refused it.
                let options = ImapAuthPlainOptions {
                    initial_request: false,
                    ensure_capabilities: true,
                    auto_id: None,
                };
                self.run(|app, imap| {
                    let at = imap.handle;
                    app.run(|io| imap_auth_plain(io, at, None, login, password, options))
                })
                .map_err(|err| BridgeError {
                    message: err.message,
                    status: Some(401),
                    ..Default::default()
                })?
            }
        };

        // NOTE: RFC 7162 section 3.1 requires ENABLE before a SELECT may
        // carry QRESYNC (else `BAD invalid select modifier`). Sent once,
        // here: ENABLE is a property of the connection, which lasts the pass.
        if self.supports_qresync() {
            let enabled = Vec1::try_from(vec![
                CapabilityEnable::CondStore,
                CapabilityEnable::from(
                    Atom::try_from("QRESYNC").expect("`QRESYNC` is a valid IMAP atom"),
                ),
            ])
            .expect("two capabilities are not none");

            // NOTE: a refused ENABLE costs only the incremental round, so
            // the capability is forgotten rather than the connection failed,
            // and every listing after takes the full round directly.
            let enabled = self.run(|app, imap| app.imap_extension_enable(imap, enabled));
            if !qresync_kept(enabled) {
                debug!("QRESYNC not named enabled, enumerating whole");
                self.state
                    .capabilities
                    .retain(|capability| capability != &Capability::QResync);
            }
        }

        Ok(())
    }

    /// Whether the server advertises QRESYNC (RFC 7162).
    fn supports_qresync(&self) -> bool {
        self.state.capabilities.contains(&Capability::QResync)
    }

    /// LIST, as `(name, attributes)` pairs, the unselectable ones out.
    ///
    /// The attributes carry RFC 6154's special-use markers: which mailbox
    /// is the trash is the server's to say, not a match on names.
    fn list(&mut self) -> Result<Vec<(String, Vec<FlagNameAttribute<'static>>)>, BridgeError> {
        let reference: Mailbox = "".try_into().expect("empty LIST reference is valid");
        let pattern: ListMailbox = "*".try_into().expect("`*` LIST pattern is valid");

        let listed = whole(
            self.run(|app, imap| app.imap_mailbox_list(imap, reference, pattern))?,
            "LIST",
        )?;

        Ok(listed
            .into_iter()
            .filter(|(_, _, attributes)| !attributes.contains(&FlagNameAttribute::Noselect))
            .map(|(mailbox, _, attributes)| {
                let name = match mailbox {
                    Mailbox::Inbox => String::from("INBOX"),
                    Mailbox::Other(other) => String::from_utf8_lossy(other.as_ref()).into_owned(),
                };
                (name, attributes)
            })
            .collect())
    }

    /// One page of a delta or a round (pimdir SYNC §4, §5, module docs).
    ///
    /// Every member is named by the header fields Annex A reads. The
    /// checkpoint is taken at a round's first EXAMINE, so what moves during
    /// the round is the next delta's.
    pub fn list_page(
        &mut self,
        mailbox: &str,
        request: &MailRequest,
    ) -> Result<MailPage, BridgeError> {
        match &request.listing {
            Listing::Delta { checkpoint } => {
                if let Some((validity, modseq)) = decode_cursor(checkpoint)
                    && modseq > 0
                    && self.supports_qresync()
                    && let Some(validity) = NonZeroU32::new(validity)
                    && let Some(delta) = self.select_qresync(mailbox, validity, modseq)?
                {
                    let mut items = Vec::with_capacity(delta.changed.len());
                    for chunk in delta.changed.chunks(IMAP_PAGE) {
                        items.extend(self.fetch_named(
                            mailbox,
                            validity.get(),
                            chunk,
                            &request.scope,
                        )?);
                    }
                    return Ok(MailPage::delta(items, delta.vanished, delta.checkpoint));
                }
                self.round_page(mailbox, None, &request.scope, false)
            }
            Listing::Round { cursor, band } => {
                self.round_page(mailbox, cursor.as_deref(), &request.scope, *band)
            }
        }
    }

    /// One page of a round over `scope`, below `cursor` when resumed.
    fn round_page(
        &mut self,
        mailbox: &str,
        cursor: Option<&str>,
        scope: &Scope,
        band: bool,
    ) -> Result<MailPage, BridgeError> {
        // NOTE: examined on every page, cache or no cache: the UIDVALIDITY
        // is what says whether the cursor still names these UIDs.
        let data = self.examine(mailbox)?;
        let validity = data.uid_validity.map(NonZeroU32::get).unwrap_or(0);

        let below = match cursor {
            None => None,
            Some(cursor) => match decode_cursor(cursor) {
                Some((held, uid)) if held == validity => Some(uid as u32),
                _ => return Ok(MailPage::rejected()),
            },
        };

        let uids = match data.exists.unwrap_or(0) {
            0 => Vec::new(),
            _ => self.scoped_uids(mailbox, validity, scope)?,
        };
        let mut remaining = uids
            .iter()
            .copied()
            .filter(|uid| below.is_none_or(|below| *uid < below));
        let page: Vec<u32> = remaining.by_ref().take(IMAP_PAGE).collect();
        let more = remaining.next().is_some();

        let items = self.fetch_named(mailbox, validity, &page, scope)?;
        let next = match (more, page.last()) {
            (true, Some(lowest)) => Some(encode_cursor(validity, u64::from(*lowest))),
            _ => None,
        };
        // NOTE: up front, on the first page: a band round keeps the
        // checkpoint it has and hands none.
        let checkpoint = (cursor.is_none() && !band)
            .then(|| encode_cursor(validity, data.highest_mod_seq.unwrap_or(0)));

        // NOTE: `SENTSINCE` and `SENTBEFORE` miss an undated message and
        // one whose `Date` runs ahead of its arrival, so the last page of a
        // narrowed round hands `UID SEARCH ALL` (SYNC §4).
        let narrowed = scope.since.is_some() || scope.until.is_some();
        let owed = owed_enumeration(narrowed, next.as_deref(), data.exists.unwrap_or(0));
        let enumerated = match owed {
            Owed::Empty => Some(Vec::new()),
            Owed::Every => Some(
                self.scoped_uids(mailbox, validity, &Scope::default())?
                    .iter()
                    .map(u32::to_string)
                    .collect(),
            ),
            Owed::Nothing => None,
        };

        Ok(MailPage::round(items, next, checkpoint).narrowed(narrowed, enumerated))
    }

    /// Sets `floor` to the `count`th newest `Date` below its ceiling.
    ///
    /// An order statistic, which one message imported years back cannot drag
    /// down: `UID SORT` where the server sorts (RFC 5256), else the newest
    /// UIDs, as [`imap_floor`] walks them, each of its steps one command or
    /// cached read of this session.
    pub fn floor(&mut self, mailbox: &str, floor: &mut Floor) -> Result<(), BridgeError> {
        let data = self.examine(mailbox)?;
        if data.exists.unwrap_or(0) == 0 {
            return Ok(());
        }
        let validity = data.uid_validity.map(NonZeroU32::get).unwrap_or(0);
        let sorts = self.state.sorts();
        let walk = pin!(imap_floor(
            Io::new(),
            mailbox,
            sorts,
            floor,
            Timestamp::now()
        ));
        let mut pump = Pump::<FloorStep, _, _>::new(walk, ReadBufferNone::default());
        loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => {
                    let read = match request {
                        FloorAsk::Sorted { ceiling, window } => FloorRead::Uids(self.sorted_uids(
                            mailbox,
                            validity,
                            ceiling.as_deref(),
                            window,
                        )),
                        FloorAsk::Scoped(scope) => {
                            FloorRead::Uids(self.scoped_uids(mailbox, validity, &scope))
                        }
                        FloorAsk::Searched(scope) => FloorRead::Uids(self.searched_uids(&scope)),
                        FloorAsk::Dates(uids) => FloorRead::Dates(
                            self.fetch_headers(mailbox, validity, &uids)
                                .map(|headers| headers.into_iter().map(dated).collect()),
                        ),
                    };
                    answer.reply(read);
                }
                PumpState::Complete(done) => return done,
            }
        }
    }

    /// The UIDs below `ceiling` (RFC 3339, none for no ceiling) in `Date`
    /// order, newest first: `UID SORT (REVERSE DATE) UTF-8 SENTBEFORE` a
    /// day above the ceiling, `SENTSINCE` `window` days below it (or below
    /// today), sorted once per session and scope.
    fn sorted_uids(
        &mut self,
        mailbox: &str,
        validity: u32,
        ceiling: Option<&str>,
        window: Option<i64>,
    ) -> Result<Vec<u32>, BridgeError> {
        let key = format!(
            "sort:{}:{}",
            ceiling.unwrap_or_default(),
            window.unwrap_or_default()
        );
        if let Some(uids) = self
            .state
            .cache_of(mailbox, validity)
            .and_then(|cache| cache.searched.get(&key))
        {
            return Ok(uids.clone());
        }

        let criteria = sort_criteria(ceiling, window, Timestamp::now())?;
        let order = Vec1::try_from(vec![SortCriterion {
            reverse: true,
            key: SortKey::Date,
        }])
        .expect("one sort criterion");

        let sorted = self.run(|app, imap| {
            app.imap_message_sort(
                imap,
                order,
                criteria,
                ImapMessageSortOptions {
                    uid: true,
                    fallback: false,
                },
            )
        })?;
        let uids: Vec<u32> = whole(sorted, "UID SORT")?
            .into_iter()
            .map(NonZeroU32::get)
            .collect();

        if let Some(cache) = self.state.cache_of(mailbox, validity) {
            cache.searched.insert(key, uids.clone());
        }
        Ok(uids)
    }

    /// The UIDs of the scope, newest first, searched once per session.
    fn scoped_uids(
        &mut self,
        mailbox: &str,
        validity: u32,
        scope: &Scope,
    ) -> Result<Vec<u32>, BridgeError> {
        let key = scope.key();
        if let Some(uids) = self
            .state
            .cache_of(mailbox, validity)
            .and_then(|cache| cache.searched.get(&key))
        {
            return Ok(uids.clone());
        }

        let uids = self.searched_uids(scope)?;
        if let Some(cache) = self.state.cache_of(mailbox, validity) {
            cache.searched.insert(key, uids.clone());
        }
        Ok(uids)
    }

    /// The UIDs of the scope in the open mailbox, newest first, uncached.
    fn searched_uids(&mut self, scope: &Scope) -> Result<Vec<u32>, BridgeError> {
        let mut criteria = Vec::new();
        if let Some(since) = scope.received_since(SENT_MARGIN_DAYS) {
            criteria.push(SearchKey::SentSince(imap_date(since)?));
        }
        if let Some(until) = scope.received_until(SENT_MARGIN_DAYS) {
            criteria.push(SearchKey::SentBefore(imap_date(until)?));
        }
        if criteria.is_empty() {
            criteria.push(SearchKey::All);
        }
        let criteria = Vec1::try_from(criteria).expect("one criterion at least");

        let searched = self.run(|app, imap| {
            app.imap_message_search(imap, criteria, ImapMessageSearchOptions { uid: true })
        })?;
        let mut uids: Vec<u32> = whole(searched, "UID SEARCH")?
            .into_iter()
            .map(NonZeroU32::get)
            .collect();
        uids.sort_unstable_by(|a, b| b.cmp(a));
        uids.dedup();
        Ok(uids)
    }

    /// The named members behind some UIDs, those dated out of `scope` out.
    ///
    /// The attachment mark comes from the top-level `Content-Type`: no
    /// `BODYSTRUCTURE`, by far the heaviest item of a bulk fetch, the mark
    /// being corrected from the parts when the message is opened.
    fn fetch_named(
        &mut self,
        mailbox: &str,
        validity: u32,
        uids: &[u32],
        scope: &Scope,
    ) -> Result<Vec<Named>, BridgeError> {
        Ok(self
            .fetch_headers(mailbox, validity, uids)?
            .into_iter()
            .filter(|(_, header)| scope.contains(header.summary.date.as_deref()))
            .map(|(uid, header)| Named::new(uid.to_string(), header.flags, header.summary))
            .collect())
    }

    /// What a listing reads of some UIDs of the mailbox, in their order,
    /// whatever their date: the header fields a floor read already taken
    /// from the cache, the others fetched. A UID gone is left out.
    fn fetch_headers(
        &mut self,
        mailbox: &str,
        validity: u32,
        uids: &[u32],
    ) -> Result<Vec<(u32, Header)>, BridgeError> {
        let cache = self.state.cache_of(mailbox, validity);
        let (mut known, missing) = known_headers(cache.as_deref(), uids);
        if !missing.is_empty() {
            let fetched = self.fetch_header_fields(mailbox, &missing)?;
            let keeps = self
                .state
                .cache
                .as_ref()
                .is_some_and(|cache| cache.stamp.1.is_some());
            if keeps && let Some(cache) = self.state.cache_of(mailbox, validity) {
                cache.headers.extend(fetched.clone());
            }
            known.extend(fetched);
        }
        Ok(uids
            .iter()
            .filter_map(|uid| known.remove(uid).map(|header| (*uid, header)))
            .collect())
    }

    /// `UID FETCH` of the markers, size, `INTERNALDATE` and header fields
    /// of some UIDs of the mailbox, opened if it is not.
    fn fetch_header_fields(
        &mut self,
        mailbox: &str,
        uids: &[u32],
    ) -> Result<Vec<(u32, Header)>, BridgeError> {
        if !self.opened(mailbox) {
            self.examine(mailbox)?;
        }

        let items = header_items();
        let set = sequence_set(uids)?;
        let options = ImapMessageFetchOptions {
            uid: true,
            ..Default::default()
        };
        let fetched =
            self.attempt(|app, imap| app.imap_message_fetch(imap, set, items, options))?;
        let fetched = match fetched {
            Ok(fetched) => fetched,
            Err(err) => match err.no() {
                // NOTE: Gmail answers NO when a message of the set went
                // meanwhile, naming none: the set is halved until it does.
                Some(text) if let Some((newer, older)) = split_refused(uids) => {
                    debug!("{mailbox}: {} headers refused: {text}", uids.len());
                    let mut headers = self.fetch_header_fields(mailbox, newer)?;
                    headers.extend(self.fetch_header_fields(mailbox, older)?);
                    return Ok(headers);
                }
                Some(text) => {
                    debug!("{mailbox}: header of {uids:?} refused: {text}");
                    return Ok(Vec::new());
                }
                None => return Err(chain(&err).into()),
            },
        };

        let (fetched, skipped) = taken_fetch(fetched);
        let headers: Vec<(u32, Header)> = fetched
            .into_values()
            .filter_map(|items| header(items.into_inner()))
            .collect();
        let read: HashSet<u32> = headers.iter().map(|(uid, _)| *uid).collect();
        unread_check(uids, skipped, |uid| read.contains(&uid))?;
        Ok(headers)
    }

    /// A QRESYNC `SELECT (QRESYNC (uidvalidity modseq))`, or [`None`]
    /// when the mailbox's handle space was rebuilt under the cursor and
    /// a full round is owed instead.
    fn select_qresync(
        &mut self,
        mailbox: &str,
        validity: NonZeroU32,
        modseq: u64,
    ) -> Result<Option<Delta>, BridgeError> {
        let Some(mod_sequence_value) = NonZeroU64::new(modseq) else {
            return Ok(None);
        };
        let name: Mailbox<'static> = mailbox
            .to_string()
            .try_into()
            .map_err(|_| format!("Invalid mailbox name `{mailbox}`"))?;

        self.state.selected = None;
        let selected = self.run(|app, imap| {
            app.imap_mailbox_select(
                imap,
                name,
                ImapMailboxSelectOptions {
                    parameters: vec![SelectParameter::QResync {
                        uid_validity: validity,
                        mod_sequence_value,
                        known_uids: None,
                        seq_match_data: None,
                    }],
                },
            )
        });

        // NOTE: a server advertising QRESYNC then refusing it owes a full
        // round, not a failed pass; logged, as the capability and the
        // ENABLE should make it unreachable.
        let (data, skipped) = match selected {
            Ok(selected) => qresync_taken(selected),
            Err(err) => {
                warn!("QRESYNC select refused for {mailbox}, enumerating whole: {err}");
                return Ok(None);
            }
        };
        self.state.selected = Some((mailbox.into(), Access::Write));
        self.state.observe(mailbox, &data);

        Ok(delta_of(mailbox, &data, skipped, validity, modseq))
    }
}

/// EXAMINE a mailbox and FETCH one message whole, by UID.
///
/// `BODY.PEEK[]`, so opening a message does not mark it read behind the
/// reader's back: a fetch is the wrong place to make that decision.
impl<H: Host> ImapSession<'_, H> {
    pub fn fetch_raw(&mut self, mailbox: &str, uid: &str) -> Result<Vec<u8>, BridgeError> {
        if !self.opened(mailbox) {
            self.examine(mailbox)?;
        }

        let sequence_set: SequenceSet = uid
            .try_into()
            .map_err(|_| format!("Invalid message id `{uid}`"))?;

        let items =
            MacroOrMessageDataItemNames::MessageDataItemNames(vec![MessageDataItemName::BodyExt {
                section: None,
                partial: None,
                peek: true,
            }]);

        let fetched = self.run(|app, imap| {
            app.imap_message_fetch(
                imap,
                sequence_set,
                items,
                ImapMessageFetchOptions {
                    uid: true,
                    ..Default::default()
                },
            )
        })?;

        taken_fetch(fetched)
            .0
            .into_values()
            .flat_map(|items| items.into_inner())
            .find_map(|item| match item {
                MessageDataItem::BodyExt { data, .. } => {
                    data.0.map(|body| body.into_inner().into_owned())
                }
                _ => None,
            })
            .ok_or_else(|| BridgeError::from(format!("No message `{uid}` in `{mailbox}`")))
    }
}

/// Some messages read whole into files, a batch at a time: what the
/// body step and a step store (`fetchMessageSources`).
impl<H: Host> ImapSession<'_, H> {
    /// Reads the messages `ids` names whole, one file each in `dir`.
    ///
    /// Sizes first, then one streamed `UID FETCH` per batch ([`batches`]).
    /// A UID with no size is gone ([`ImapSources::gone`]); a refused batch
    /// is read one message at a time, one the server fails to hand left out.
    /// A batch failing with its answer part unread (a body over its bound,
    /// a FETCH line naming no UID) opens the connection again first
    /// ([`Self::reopen`]); one naming no UID reads every batch after it one
    /// message at a time.
    pub fn fetch_sources(
        &mut self,
        mailbox: &str,
        ids: &[String],
        dir: &Path,
    ) -> Result<ImapSources, BridgeError> {
        let mut gone: Vec<String> = Vec::new();
        let mut uids = Vec::with_capacity(ids.len());
        for id in ids {
            match id.parse::<u32>() {
                Ok(uid) => uids.push(uid),
                Err(_) => gone.push(id.clone()),
            }
        }
        if uids.is_empty() {
            return Ok(ImapSources {
                fetched: Vec::new(),
                gone,
            });
        }
        if !self.opened(mailbox) {
            self.examine(mailbox)?;
        }

        let sizes = self.sizes(&uids)?;
        gone.extend(
            uids.iter()
                .filter(|uid| !sizes.contains_key(uid))
                .map(u32::to_string),
        );
        let mut written = Vec::with_capacity(sizes.len());
        for batch in batches(&uids, &sizes) {
            let streamed = match self.state.alone {
                true => Err(Refusal::Refused(
                    "the server names no UID in a batch".into(),
                )),
                false => self.stream_batch(&batch, &sizes, dir, &mut written),
            };
            let refused = match streamed {
                Ok(()) => None,
                Err(Refusal::Refused(err)) => Some(err),
                Err(Refusal::OutOfStep(err)) => {
                    self.reopen()?;
                    Some(err)
                }
                Err(Refusal::Failed(err)) => return Err(err),
            };
            if let Some(err) = refused {
                warn!("batch of {} refused in {mailbox}: {err}", batch.len());
                for uid in batch {
                    if written.iter().any(|source| source.id == uid.to_string()) {
                        continue;
                    }
                    match self.fetch_raw(mailbox, &uid.to_string()) {
                        Ok(bytes) => written.push(write_source(dir, uid, &bytes)?),
                        Err(err) => warn!("source of {uid} not read: {err}"),
                    }
                }
            }
        }
        Ok(ImapSources {
            fetched: written,
            gone,
        })
    }

    /// The sizes the server declares for some UIDs of the open mailbox,
    /// a UID gone left out.
    fn sizes(&mut self, uids: &[u32]) -> Result<HashMap<u32, u64>, BridgeError> {
        let items = MacroOrMessageDataItemNames::MessageDataItemNames(vec![
            MessageDataItemName::Uid,
            MessageDataItemName::Rfc822Size,
        ]);
        let set = sequence_set(uids)?;
        let options = ImapMessageFetchOptions {
            uid: true,
            ..Default::default()
        };
        let fetched = self.run(|app, imap| app.imap_message_fetch(imap, set, items, options))?;

        let (fetched, skipped) = taken_fetch(fetched);
        let sizes = sizes_of(fetched);
        unread_check(uids, skipped, |uid| sizes.contains_key(&uid))?;
        Ok(sizes)
    }

    /// One streamed `UID FETCH <set> (UID BODY.PEEK[])`, each body written
    /// to its file in `dir` as its octets arrive, never held whole, and
    /// refused past its declared size ([`literal_bound`]).
    ///
    /// The transport or the disk failing is no refusal of the batch: the
    /// file being written is left as it stands, and the connection, left
    /// inside the answer, opens again before its next command.
    fn stream_batch(
        &mut self,
        uids: &[u32],
        sizes: &HashMap<u32, u64>,
        dir: &Path,
        written: &mut Vec<ImapSource>,
    ) -> Result<(), Refusal> {
        let opts = ImapMessageFetchStreamBatchOptions {
            uid: true,
            max_literal_len: MAX_MESSAGE_SIZE,
            sizes: uids
                .iter()
                .filter_map(|uid| Some((*uid, literal_bound(*sizes.get(uid)?))))
                .collect::<BTreeMap<_, _>>(),
        };
        let set = sequence_set(uids)?;
        let mut files = BodyFiles::new(dir.to_path_buf());
        let batched = self.on_app(Some(&mut files), |app, imap| {
            app.imap_message_fetch_stream_batch(imap, set, opts)
        });
        written.append(&mut files.written);

        let Err(err) = batched else {
            return Ok(());
        };
        let (refusal, alone) = refusal_of(&err);
        if let Refusal::Failed(_) = refusal {
            self.state.out_of_step = true;
            return Err(refusal);
        }
        files.discard();
        self.state.alone |= alone;

        Err(refusal)
    }
}

/// What a read of some messages brought ([`ImapSession::fetch_sources`]).
#[derive(Debug, Default)]
pub struct ImapSources {
    /// The messages read, each written to its file.
    pub fetched: Vec<ImapSource>,
    /// The ids the mailbox holds no message under: expunged since they
    /// were listed, or no UID at all.
    pub gone: Vec<String>,
}

/// One message read whole into a file.
#[derive(Debug)]
pub struct ImapSource {
    /// The message's UID.
    pub id: String,
    /// The file it was written to.
    pub path: PathBuf,
    /// Its length in bytes.
    pub size: u64,
}

/// Why a streamed batch stopped short.
enum Refusal {
    /// The server answered NO or BAD: the connection stands, and the batch
    /// can be read one message after another.
    Refused(BridgeError),
    /// The batch failed with its answer part unread on the connection,
    /// which opens again before the batch is read one message after another.
    OutOfStep(BridgeError),
    /// The connection or the disk failed: nothing more is read.
    Failed(BridgeError),
}

impl From<BridgeError> for Refusal {
    fn from(err: BridgeError) -> Self {
        Self::Failed(err)
    }
}

impl From<String> for Refusal {
    fn from(err: String) -> Self {
        Self::Failed(err.into())
    }
}

/// The most octets a body declared `size` octets long may stream: twice
/// its `RFC822.SIZE` and 64 KiB more, since some servers (Exchange) state an
/// estimate, within [`MAX_MESSAGE_SIZE`].
fn literal_bound(size: u64) -> u32 {
    let bound = size.saturating_mul(2).saturating_add(64 * 1024);
    u32::try_from(bound)
        .unwrap_or(u32::MAX)
        .min(MAX_MESSAGE_SIZE)
}

/// Some UIDs cut into the batches a streamed fetch reads, in their order:
/// at most [`BODY_BATCH`] messages and about [`BODY_BATCH_BYTES`] by the
/// sizes the server declared, a message past it alone, a UID it declared
/// no size for (gone) left out.
fn batches(uids: &[u32], sizes: &HashMap<u32, u64>) -> Vec<Vec<u32>> {
    let mut batches = Vec::new();
    let mut batch: Vec<u32> = Vec::new();
    let mut bytes = 0;
    for uid in uids {
        let Some(size) = sizes.get(uid).copied() else {
            continue;
        };
        if !batch.is_empty() && (batch.len() >= BODY_BATCH || bytes + size > BODY_BATCH_BYTES) {
            batches.push(mem::take(&mut batch));
            bytes = 0;
        }
        batch.push(*uid);
        bytes += size;
    }
    if !batch.is_empty() {
        batches.push(batch);
    }
    batches
}

/// Writes one message read alone to its file in `dir`.
fn write_source(dir: &Path, uid: u32, bytes: &[u8]) -> Result<ImapSource, BridgeError> {
    let path = source_path(dir, &uid.to_string());
    fs::write(&path, bytes).map_err(|err| format!("Could not write `{uid}`: {err}"))?;
    Ok(ImapSource {
        id: uid.to_string(),
        path,
        size: bytes.len() as u64,
    })
}

/// The write verbs: what a push carries out on a message (pimdir SYNC §4).
///
/// SELECT, as a read-only mailbox refuses STORE and MOVE. Silent variants
/// throughout: the echoing form's untagged FETCH is parsed for nothing.
impl<H: Host> ImapSession<'_, H> {
    /// SELECT a mailbox, then add or remove one marker on one message,
    /// addressed by UID.
    pub fn store_flag(
        &mut self,
        mailbox: &str,
        uid: &str,
        flag: &str,
        add: bool,
    ) -> Result<(), BridgeError> {
        self.select(mailbox)?;

        // NOTE: owned, so the coroutine outlives the borrowed marker.
        let owned = flag.to_string();
        let flag: Flag<'static> = Flag::try_from(owned.as_str())
            .map(|flag| flag.into_static())
            .map_err(|_| format!("Invalid message marker `{flag}`"))?;

        let set = uids(uid)?;
        let kind = match add {
            true => StoreType::Add,
            false => StoreType::Remove,
        };
        let options = ImapMessageStoreOptions { uid: true };

        self.write(|app, imap| {
            app.run(move |io| {
                let store =
                    imap_message_store_silent(io, imap.handle, set, kind, vec![flag], options);
                imap.run(store)
            })
        })
    }

    /// Relocates one message into `target` (pimdir SYNC §4), answering the
    /// UID the server states it took there (`COPYUID`, RFC 4315), `None`
    /// when it states none.
    ///
    /// MOVE (RFC 6851) where the server has it, else COPY then the disposal
    /// [`Self::destroy`] makes, the COPY skipped when `target` holds the
    /// `Message-ID`: a relocation rerun after a lost answer filed it already,
    /// stating no UID.
    pub fn relocate(
        &mut self,
        mailbox: &str,
        uid: &str,
        target: &str,
    ) -> Result<Option<String>, BridgeError> {
        let copied = match relocation(&self.state.capabilities) {
            Relocation::Move => {
                self.select(mailbox)?;
                let (set, into) = (uids(uid)?, mailbox_name(target)?);
                let options = ImapMessageMoveOptions { uid: true };
                self.write(|app, imap| app.imap_message_move(imap, set, into, options))?
            }
            Relocation::CopyThenDispose => {
                let relocate = ImapRelocate {
                    mailbox: mailbox.to_string(),
                    source: mailbox_name(mailbox)?,
                    uid: uid
                        .parse()
                        .map_err(|_| format!("Invalid message id `{uid}`"))?,
                    set: uids(uid)?,
                    target: target.to_string(),
                    into: mailbox_name(target)?,
                    disposal: disposal(&self.state.capabilities),
                };
                self.relocate_by_copy(relocate)?
            }
        };

        Ok(copied.and_then(|code| assigned(&code, uid)))
    }

    /// Runs [`imap_relocate`] on the connection, opened again first when an
    /// earlier command left it out of step, the mailbox it leaves open and
    /// what it read of it kept past the call.
    fn relocate_by_copy(
        &mut self,
        relocate: ImapRelocate,
    ) -> Result<Option<ImapCopyUid>, BridgeError> {
        if self.state.stale() {
            self.reopen()?;
        }

        let mut selected = self.state.selected.take();
        let mut cache = self.state.cache.take();
        let opened = ImapOpened {
            selected: &mut selected,
            cache: &mut cache,
        };
        let relocated = self.on_app(None, |app, imap| {
            app.run(|io| imap_relocate(io, imap, opened, relocate))
        });
        self.state.selected = selected;
        self.state.cache = cache;

        relocated.map_err(|err| {
            let (err, out_of_step) = err.bridge();
            self.state.out_of_step |= out_of_step;
            err
        })
    }

    /// Whether `target` holds a message with the `Message-ID` of message
    /// `uid` of `mailbox`; false when it carries none, which nothing could
    /// tell apart.
    fn copied(&mut self, mailbox: &str, uid: &str, target: &str) -> Result<bool, BridgeError> {
        let number: u32 = uid
            .parse()
            .map_err(|_| format!("Invalid message id `{uid}`"))?;
        let id = self
            .fetch_header_fields(mailbox, &[number])?
            .into_iter()
            .next()
            .and_then(|(_, header)| header.summary.message_id);
        let found = match &id {
            Some(id) => self.holds(target, id)?,
            None => Vec::new(),
        };
        Ok(!copy_owed(id.as_deref(), &found))
    }

    /// The UIDs of the messages of `mailbox` whose `Message-ID` is `id`
    /// (its angle brackets off), by `UID SEARCH HEADER`.
    fn holds(&mut self, mailbox: &str, id: &str) -> Result<Vec<u32>, BridgeError> {
        self.examine(mailbox)?;

        let criteria = message_id_search(id)?;

        let found = self.run(|app, imap| {
            app.imap_message_search(imap, criteria, ImapMessageSearchOptions { uid: true })
        })?;
        Ok(whole(found, "UID SEARCH")?
            .into_iter()
            .map(NonZeroU32::get)
            .collect())
    }

    /// Copies one message into `target`, unless it holds its `Message-ID`.
    pub fn copy(&mut self, mailbox: &str, uid: &str, target: &str) -> Result<(), BridgeError> {
        if self.copied(mailbox, uid, target)? {
            return Ok(());
        }
        self.select(mailbox)?;
        let (set, into) = (uids(uid)?, mailbox_name(target)?);
        let options = ImapMessageCopyOptions { uid: true };
        self.write(|app, imap| app.imap_message_copy(imap, set, into, options))?;

        Ok(())
    }

    /// Deletes one message for good: `\Deleted`, then `UID EXPUNGE` of
    /// that one message where the server announces UIDPLUS (RFC 4315).
    ///
    /// The marker alone otherwise: a plain EXPUNGE is mailbox-wide, so it
    /// would take every message another client had marked.
    pub fn destroy(&mut self, mailbox: &str, uid: &str) -> Result<(), BridgeError> {
        self.select(mailbox)?;
        self.dispose(uid)
    }

    /// Marks one message of the selected mailbox `\Deleted`, then expunges
    /// it where [`disposal`] says the server can do so for that one alone.
    fn dispose(&mut self, uid: &str) -> Result<(), BridgeError> {
        let set = uids(uid)?;
        let options = ImapMessageStoreOptions { uid: true };
        let deleted = vec![Flag::Deleted];

        self.write(|app, imap| {
            app.run(move |io| {
                let kind = StoreType::Add;
                let store = imap_message_store_silent(io, imap.handle, set, kind, deleted, options);
                imap.run(store)
            })
        })?;

        if disposal(&self.state.capabilities) == Disposal::Expunge {
            let set = uids(uid)?;
            self.write(|app, imap| app.imap_message_expunge_uid(imap, set))?;
        }

        Ok(())
    }

    /// Pushes an originless staged create: a sent copy appended to `mailbox`.
    ///
    /// Skipped when `mailbox` already holds the message's `Message-ID`: an
    /// append whose answer was lost stays staged and comes back on the next
    /// pass, and a server filing sent mail itself holds the copy already.
    pub fn append(
        &mut self,
        mailbox: &str,
        message: Vec<u8>,
        flags: &[String],
    ) -> Result<(), BridgeError> {
        let id = mail::message_id(&message);
        let found = match &id {
            Some(id) => self.holds(mailbox, id)?,
            None => Vec::new(),
        };
        if !copy_owed(id.as_deref(), &found) {
            let id = id.unwrap_or_default();
            debug!("{mailbox}: holds <{id}> already, not appended");
            return Ok(());
        }

        let mut owned = Vec::with_capacity(flags.len());
        // NOTE: `\Recent` is the server's alone (RFC 3501 section 2.3.2),
        // refused on an APPEND.
        for flag in flags
            .iter()
            .filter(|flag| !flag.eq_ignore_ascii_case("\\Recent"))
        {
            let parsed = Flag::try_from(flag.as_str())
                .map(|flag| flag.into_static())
                .map_err(|_| format!("Invalid message marker `{flag}`"))?;
            owned.push(parsed);
        }

        let into = mailbox_name(mailbox)?;
        let options = ImapMessageAppendOptions {
            flags: owned,
            ..Default::default()
        };
        self.write(|app, imap| app.imap_message_append(imap, into, &message, options))?;

        Ok(())
    }

    /// Whether the mailbox is already open, either way: both a SELECT and
    /// an EXAMINE allow a read.
    fn opened(&self, mailbox: &str) -> bool {
        matches!(&self.state.selected, Some((open, _)) if open == mailbox)
    }

    /// EXAMINE one mailbox, whether or not it is already open, and answer
    /// what the server said about it.
    ///
    /// Read-only, and deliberately: a listing must not clear anyone's
    /// `\Recent`, which is what a SELECT of the same mailbox would do.
    fn examine(&mut self, mailbox: &str) -> Result<ExamineData, BridgeError> {
        // NOTE: owned, so the coroutine outlives the borrowed name.
        let name: Mailbox<'static> = mailbox
            .to_string()
            .try_into()
            .map_err(|_| format!("Invalid mailbox name `{mailbox}`"))?;

        self.state.selected = None;
        let answer = self.attempt(|app, imap| {
            app.imap_mailbox_examine(imap, name, ImapMailboxExamineOptions::default())
        })?;
        let data = match answer {
            Ok(output) => examined(output)?,
            Err(err) => return Err(examine_failure(&err)),
        };
        self.state.selected = Some((mailbox.into(), Access::Read));
        self.state.observe(mailbox, &data);

        Ok(data)
    }

    /// SELECT one mailbox for writing, unless it already is.
    fn select(&mut self, mailbox: &str) -> Result<(), BridgeError> {
        if self.state.selected.as_ref() == Some(&(mailbox.into(), Access::Write)) {
            return Ok(());
        }

        let name: Mailbox<'static> = mailbox
            .to_string()
            .try_into()
            .map_err(|_| format!("Invalid mailbox name `{mailbox}`"))?;

        // NOTE: recorded before the command rather than after it. A
        // select that failed part-way leaves the connection on a mailbox
        // nobody can name, and claiming the old one is still open would
        // send the next command somewhere it was never meant to go.
        self.state.selected = None;
        // NOTE: a write moves what a read cached, and no EXAMINE says so
        // before the next read.
        self.state.cache = None;
        match self.attempt(|app, imap| {
            app.imap_mailbox_select(imap, name, ImapMailboxSelectOptions::default())
        })? {
            Ok(_) => {}
            Err(err) => return Err(examine_failure(&err)),
        }
        self.state.selected = Some((mailbox.into(), Access::Write));

        Ok(())
    }
}

/// The data of an answer and how many responses it did not read whole:
/// those it skipped, and the FETCH responses it decoded in part (io-imap
/// 0.11), which 0.9 skipped whole.
fn taken<T>(output: ImapCommandOutput<T>) -> (T, usize) {
    for alert in &output.alerts {
        warn!("server alert: {alert}");
    }
    (output.data, output.skipped.len() + output.partial.len())
}

/// A FETCH answer as [`taken`] reads it, without the messages it decoded
/// in part: a line lacking an item asked (a `FLAGS` the codec does not
/// read, a header) would read as a message stating none, so it reads as
/// unread instead.
fn taken_fetch(output: ImapCommandOutput<Fetched>) -> (Fetched, usize) {
    let partial: Vec<NonZeroU32> = output.partial.iter().map(|line| line.seq).collect();
    let (mut data, unread) = taken(output);
    for seq in partial {
        data.remove(&seq);
    }
    (data, unread)
}

/// The messages a FETCH answered, by sequence number.
type Fetched = BTreeMap<NonZeroU32, Vec1<MessageDataItem<'static>>>;

/// The data of a listing, refused when it skipped a response unread.
fn whole<T>(output: ImapCommandOutput<T>, command: &str) -> Result<T, BridgeError> {
    match taken(output) {
        (data, 0) => Ok(data),
        (_, skipped) => Err(unread(command, skipped)),
    }
}

/// A listing lacking what the responses it could not read held.
fn unread(command: &str, skipped: usize) -> BridgeError {
    format!("IMAP {command} is not whole, responses unread: {skipped}").into()
}

/// A mailbox the server refused to open ([`MAILBOX_REFUSED`]).
fn refused(err: &impl Display) -> BridgeError {
    BridgeError {
        message: err.to_string(),
        status: Some(MAILBOX_REFUSED),
        ..Default::default()
    }
}

/// The failure of an `EXAMINE` or a `SELECT`: a `NO` is a mailbox the
/// server refused to open ([`refused`]), anything else its chain.
fn examine_failure(err: &ImapClientError) -> BridgeError {
    match err.no() {
        Some(_) => refused(err),
        None => chain(err).into(),
    }
}

/// What an `EXAMINE` answered, refused when it skipped a line and stated
/// no `EXISTS`: no count reads as an empty mailbox.
fn examined(output: ImapCommandOutput<ExamineData>) -> Result<ExamineData, BridgeError> {
    let (data, skipped) = taken(output);
    if skipped > 0 && data.exists.is_none() {
        return Err(unread("EXAMINE", skipped));
    }
    Ok(data)
}

/// The two halves a header `UID FETCH` refused with a `NO` is asked again
/// in, none for a single UID: Gmail refuses a set holding a message gone
/// meanwhile, naming none.
fn split_refused(uids: &[u32]) -> Option<(&[u32], &[u32])> {
    (uids.len() > 1).then(|| uids.split_at(uids.len() / 2))
}

/// Fails a `UID FETCH` that skipped a line while one of the UIDs `asked`
/// got none `read`: a UID with no line is gone, unless the line skipped
/// was its own.
fn unread_check(
    asked: &[u32],
    skipped: usize,
    read: impl Fn(u32) -> bool,
) -> Result<(), BridgeError> {
    if skipped > 0 && asked.iter().any(|uid| !read(*uid)) {
        return Err(unread("UID FETCH", skipped));
    }
    Ok(())
}

/// The sizes a `UID FETCH (UID RFC822.SIZE)` answered, by UID, a line
/// naming no UID left out.
fn sizes_of(fetched: Fetched) -> HashMap<u32, u64> {
    let mut sizes = HashMap::new();
    for items in fetched.into_values() {
        let mut uid = None;
        let mut size = 0;
        for item in items.into_inner() {
            match item {
                MessageDataItem::Uid(value) => uid = Some(value.get()),
                MessageDataItem::Rfc822Size(value) => size = u64::from(value),
                _ => {}
            }
        }
        if let Some(uid) = uid {
            sizes.insert(uid, size);
        }
    }
    sizes
}

/// The criteria of a floor's `UID SORT` below `ceiling` (RFC 3339, none
/// for no ceiling): `SENTBEFORE` a day above it, `SENTSINCE` `window` days
/// below it (or below `now`), `ALL` without either.
fn sort_criteria(
    ceiling: Option<&str>,
    window: Option<i64>,
    now: Timestamp,
) -> Result<Vec1<SearchKey<'static>>, BridgeError> {
    let top = ceiling.and_then(|ceiling| ceiling.parse::<Timestamp>().ok());
    let mut criteria = Vec::new();
    if let Some(top) = top {
        let before = top
            .checked_add(SignedDuration::from_hours(24 * SENT_MARGIN_DAYS))
            .map_err(|err| err.to_string())?;
        criteria.push(SearchKey::SentBefore(imap_date(before)?));
    }
    if let Some(days) = window {
        let since = top
            .unwrap_or(now)
            .checked_sub(SignedDuration::from_hours(24 * days))
            .map_err(|err| err.to_string())?;
        criteria.push(SearchKey::SentSince(imap_date(since)?));
    }
    if criteria.is_empty() {
        criteria.push(SearchKey::All);
    }
    Ok(Vec1::try_from(criteria).expect("one criterion at least"))
}

/// The header fields `cache` holds of `uids`, and the UIDs it lacks, in
/// their order: what a read fetches, a floor's reads reused.
fn known_headers(cache: Option<&Cache>, uids: &[u32]) -> (HashMap<u32, Header>, Vec<u32>) {
    let mut known = HashMap::new();
    if let Some(cache) = cache {
        for uid in uids {
            if let Some(header) = cache.headers.get(uid) {
                known.insert(*uid, header.clone());
            }
        }
    }
    let missing = uids
        .iter()
        .copied()
        .filter(|uid| !known.contains_key(uid))
        .collect();
    (known, missing)
}

/// What a floor reads of a message's header fields.
fn dated((_, header): (u32, Header)) -> Dated {
    Dated {
        date: header.summary.date,
        received: header.received,
    }
}

/// Whether a sampled floor is settled: full, nothing of the last part
/// among its `count` newest dates (`newer`), and nothing of it `received`
/// at or past the floor.
fn settled(floor: &Floor, newer: bool, received: &[Timestamp]) -> bool {
    let at = floor.floor().and_then(|at| at.parse::<Timestamp>().ok());
    at.is_some_and(|at| !newer && received.iter().all(|r| *r < at))
}

/// What the last page of a round hands beside its members.
#[derive(Debug, Eq, PartialEq)]
enum Owed {
    /// Nothing: the round is whole, or more pages follow.
    Nothing,
    /// An empty enumeration: the mailbox holds nothing.
    Empty,
    /// Every UID of the mailbox, `UID SEARCH ALL`.
    Every,
}

/// What the page of a round `narrowed` by date owes once it has no `next`
/// page, in a mailbox holding `exists` messages.
///
/// `SENTSINCE` and `SENTBEFORE` miss an undated message and one whose
/// `Date` runs ahead of its arrival, so the last page of a narrowed round
/// hands every UID (pimdir SYNC §4).
fn owed_enumeration(narrowed: bool, next: Option<&str>, exists: u32) -> Owed {
    match (narrowed, next, exists) {
        (true, None, 0) => Owed::Empty,
        (true, None, _) => Owed::Every,
        _ => Owed::Nothing,
    }
}

/// Whether the `ENABLE` answer keeps QRESYNC: named in its `ENABLED`, in
/// any case ([`names_qresync`]). A refused `ENABLE` costs only the
/// incremental round, so it forgets the capability rather than failing.
fn qresync_kept(enabled: Result<Option<Vec<CapabilityEnable<'static>>>, BridgeError>) -> bool {
    match enabled {
        Ok(enabled) => names_qresync(&enabled.unwrap_or_default()),
        Err(err) => {
            warn!("QRESYNC not enabled, enumerating whole: {err}");
            false
        }
    }
}

/// A QRESYNC `SELECT`'s data and how many responses it did not read
/// whole ([`taken`]), a change read in part left out: the next delta
/// reads it again, the checkpoint kept.
fn qresync_taken(mut selected: ImapCommandOutput<ExamineData>) -> (ExamineData, usize) {
    let partial: Vec<NonZeroU32> = selected.partial.iter().map(|line| line.seq).collect();
    selected
        .data
        .changed
        .retain(|fetch| !partial.contains(&fetch.seq));
    taken(selected)
}

/// The delta a QRESYNC `SELECT` of `mailbox` from `(validity, modseq)`
/// read, `skipped` responses unread; [`None`] under a new UIDVALIDITY,
/// where every held UID names another message (RFC 3501 2.3.1.1) and a
/// full round is owed.
///
/// A skipped line keeps the checkpoint, for the next delta to ask again.
fn delta_of(
    mailbox: &str,
    data: &ExamineData,
    skipped: usize,
    validity: NonZeroU32,
    modseq: u64,
) -> Option<Delta> {
    let validity_now = data.uid_validity.map(NonZeroU32::get).unwrap_or(0);
    if validity_now != validity.get() {
        return None;
    }

    let reached = match skipped {
        0 => data.highest_mod_seq.unwrap_or(modseq),
        _ => {
            debug!("{mailbox}: {skipped} QRESYNC responses unread, checkpoint kept");
            modseq
        }
    };

    Some(Delta {
        changed: data
            .changed
            .iter()
            .filter_map(|fetch| uid_of(&fetch.items.clone().into_inner()))
            .collect(),
        vanished: data
            .vanished_earlier
            .iter()
            .flat_map(|range| range.start().get()..=range.end().get())
            .map(|uid| uid.to_string())
            .collect(),
        checkpoint: encode_cursor(validity_now, reached),
    })
}

/// Why a streamed batch failed ([`Refusal`]), and whether the server
/// names no UID on a batched body's FETCH line, so every batch after it
/// is read one message after another.
fn refusal_of(err: &ImapClientError) -> (Refusal, bool) {
    if let Some(failed) = host_failure(err) {
        return (Refusal::Failed(failed.clone()), false);
    }
    match err {
        ImapClientError::MessageFetchStreamBatch(
            ImapMessageFetchStreamBatchError::No(_) | ImapMessageFetchStreamBatchError::Bad(_),
        ) => (Refusal::Refused(chain(err).into()), false),
        ImapClientError::MessageFetchStreamBatch(ImapMessageFetchStreamBatchError::UidMissing) => {
            (Refusal::OutOfStep(chain(err).into()), true)
        }
        _ => (Refusal::OutOfStep(chain(err).into()), false),
    }
}

/// Whether a COPY or an APPEND is still owed: the message names no
/// `Message-ID` to look for, or the target's search `found` none under
/// it. A rerun after a lost answer finds the copy it made, and makes no
/// second.
fn copy_owed(message_id: Option<&str>, found: &[u32]) -> bool {
    message_id.is_none() || found.is_empty()
}

/// Whether a command's failure leaves the connection out of step, to
/// open again before the next command: the wire failed under it
/// ([`host_failure`]), or its answer was left part unread
/// ([`AnswerFailure::left_unread`]).
fn leaves_out_of_step<E: Error + AnswerFailure + 'static>(err: &E) -> bool {
    host_failure(err).is_some() || err.left_unread()
}

/// Whether a `NO` refuses the change as it stands (pimdir SYNC §4), as
/// neverest reads it: the message the server cannot parse (`PARSE`), one
/// too large for it (`TOOBIG`, RFC 7889), a write it can never do
/// (`CANNOT`) or one the account may not make (`NOPERM`, RFC 5530 §3). A
/// `NO` naming none, or a state that passes (`OVERQUOTA`, `INUSE`,
/// `UNAVAILABLE`), cannot tell.
fn refuses_as_it_stands(status: &ImapStatusError) -> bool {
    match &status.code {
        Some(Code::Parse | Code::TooBig) => true,
        Some(Code::Other(code)) => [&b"CANNOT"[..], b"NOPERM", b"TOOBIG"]
            .iter()
            .any(|name| code.inner().eq_ignore_ascii_case(name)),
        _ => false,
    }
}

/// The failure of a write's command, read for the `NO` it answered.
trait AnswerFailure {
    /// Whether the command failed before its answer was read to its end:
    /// anything but a tagged `NO` or `BAD` or an `OK` that named nothing.
    ///
    /// The rest of the answer would be read as the next command's, or the
    /// connection is gone (a `BYE`, an end of stream): it opens again.
    fn left_unread(&self) -> bool;
}

/// A command run through the session: a `NO` or a `BAD` read it whole, and
/// so did a FETCH or a SORT whose answer missed data or a sequence set.
impl AnswerFailure for ImapClientError {
    fn left_unread(&self) -> bool {
        match self {
            Self::Greeting(_) => true,
            Self::MessageFetch(ImapMessageFetchError::MissingData) => false,
            Self::MessageSort(
                ImapMessageSortError::MissingData
                | ImapMessageSortError::InvalidSequenceSet
                | ImapMessageSortError::Fetch(ImapMessageFetchError::MissingData),
            ) => false,
            err => err.status().is_none(),
        }
    }
}

impl AnswerFailure for ImapAuthPlainError {
    fn left_unread(&self) -> bool {
        !matches!(self, Self::Command(err) if err.status().is_some())
    }
}

impl AnswerFailure for ImapAuthXoauth2Error {
    fn left_unread(&self) -> bool {
        !matches!(self, Self::NoWithError { .. })
            && !matches!(self, Self::Command(err) if err.status().is_some())
    }
}

/// The failure of a write's command, read for the `NO` it answered.
trait WriteFailure {
    /// The `NO` completion the server answered, none for another failure.
    fn no(&self) -> Option<&ImapStatusError>;
}

impl WriteFailure for ImapClientError {
    fn no(&self) -> Option<&ImapStatusError> {
        self.status().filter(|status| status.kind == StatusKind::No)
    }
}

/// One message's UID as the sequence set a UID command takes.
fn uids(uid: &str) -> Result<SequenceSet, BridgeError> {
    uid.try_into()
        .map_err(|_| BridgeError::from(format!("Invalid message id `{uid}`")))
}

/// One mailbox name as a command takes it.
fn mailbox_name(name: &str) -> Result<Mailbox<'static>, BridgeError> {
    name.to_string()
        .try_into()
        .map_err(|_| BridgeError::from(format!("Invalid mailbox name `{name}`")))
}

/// The UID a `COPYUID` code states `uid` took in the destination, `None`
/// when the code names it not.
fn assigned(code: &ImapCopyUid, uid: &str) -> Option<String> {
    let uid: u32 = uid.parse().ok()?;
    let mut at = 0u64;
    for range in &code.source {
        let (start, end) = (range.start().get(), range.end().get());
        if (start..=end).contains(&uid) {
            at += u64::from(uid - start);
            let mut left = at;
            for range in &code.destination {
                let len = u64::from(range.end().get() - range.start().get()) + 1;
                if left < len {
                    return Some((u64::from(range.start().get()) + left).to_string());
                }
                left -= len;
            }
            return None;
        }
        at += u64::from(end - start) + 1;
    }
    None
}

/// How a server relocates one message.
#[derive(Debug, Eq, PartialEq)]
enum Relocation {
    /// One MOVE (RFC 6851).
    Move,
    /// A COPY, then the original disposed of as [`disposal`] says.
    CopyThenDispose,
}

/// How a server disposes of one message marked `\Deleted`.
#[derive(Debug, Eq, PartialEq)]
enum Disposal {
    /// `UID EXPUNGE` of that one message (RFC 4315).
    Expunge,
    /// The marker alone: an EXPUNGE without UIDPLUS is mailbox-wide.
    Mark,
}

/// How a server announcing `capabilities` relocates one message.
fn relocation(capabilities: &[Capability<'static>]) -> Relocation {
    match capabilities.contains(&Capability::Move) {
        true => Relocation::Move,
        false => Relocation::CopyThenDispose,
    }
}

/// Whether an `ENABLED` answer names QRESYNC, in any case (RFC 7162
/// section 3.1): a bare `OK` enabled nothing.
fn names_qresync(enabled: &[CapabilityEnable<'static>]) -> bool {
    enabled
        .iter()
        .any(|capability| capability.to_string().eq_ignore_ascii_case("QRESYNC"))
}

/// How a server announcing `capabilities` disposes of one message.
fn disposal(capabilities: &[Capability<'static>]) -> Disposal {
    match capabilities.contains(&Capability::UidPlus) {
        true => Disposal::Expunge,
        false => Disposal::Mark,
    }
}

/// One FETCH response's items as the UID it names and what a listing
/// reads of it, the summary derived from its header fields; [`None`] when
/// it carried no UID, which is nothing this can address.
fn header(items: Vec<MessageDataItem<'static>>) -> Option<(u32, Header)> {
    let mut uid = None;
    let mut flags = Vec::new();
    let mut size = None;
    let mut received = None;
    let mut fields = Vec::new();

    for item in items {
        match item {
            MessageDataItem::Uid(value) => uid = Some(value.get()),
            MessageDataItem::Flags(fetched) => flags = flag_names(&fetched),
            MessageDataItem::Rfc822Size(value) => size = Some(u64::from(value)),
            MessageDataItem::InternalDate(date) => {
                received = Timestamp::from_second(date.as_ref().timestamp()).ok();
            }
            MessageDataItem::BodyExt { data, .. } => {
                if let Some(bytes) = data.0 {
                    fields = bytes.into_inner().into_owned();
                }
            }
            _ => {}
        }
    }

    let derivation = derive_meta(&fields, size, None);
    let Some(PimdirSummary::Mail(summary)) = derivation.summary else {
        return None;
    };
    Some((
        uid?,
        Header {
            flags,
            summary,
            received,
        },
    ))
}

/// What a header `UID FETCH` asks of each message: its markers, size,
/// `INTERNALDATE` and [`HEADER_FIELDS`], read without setting `\Seen`.
fn header_items() -> MacroOrMessageDataItemNames<'static> {
    let fields = HEADER_FIELDS
        .iter()
        .map(|field| AString::try_from(*field).expect("a header name is an IMAP atom"))
        .collect::<Vec<_>>();
    MacroOrMessageDataItemNames::MessageDataItemNames(vec![
        MessageDataItemName::Uid,
        MessageDataItemName::Flags,
        MessageDataItemName::Rfc822Size,
        MessageDataItemName::InternalDate,
        MessageDataItemName::BodyExt {
            section: Some(Section::HeaderFields(
                None,
                Vec1::try_from(fields).expect("header fields are not none"),
            )),
            partial: None,
            peek: true,
        },
    ])
}

/// The `UID SEARCH` criteria of the messages whose `Message-ID` is `id`,
/// its angle brackets off.
fn message_id_search(id: &str) -> Result<Vec1<SearchKey<'static>>, BridgeError> {
    let field = AString::try_from("MESSAGE-ID").expect("a header name is an IMAP atom");
    let value = AString::try_from(format!("<{id}>").as_str())
        .map_err(|_| format!("Invalid Message-ID `{id}`"))?
        .into_static();
    Ok(Vec1::try_from(vec![SearchKey::Header(field, value)]).expect("one criterion"))
}

/// Some UIDs as the sequence set a UID command takes.
fn sequence_set(uids: &[u32]) -> Result<SequenceSet, BridgeError> {
    let set = uids
        .iter()
        .map(u32::to_string)
        .collect::<Vec<_>>()
        .join(",");
    set.as_str()
        .try_into()
        .map_err(|_| BridgeError::from(format!("Invalid sequence set `{set}`")))
}

/// The markers of a FETCH response, as the store spells them.
fn flag_names(fetched: &[FlagFetch<'static>]) -> Vec<String> {
    fetched
        .iter()
        .filter_map(|flag| match flag {
            FlagFetch::Flag(flag) => Some(flag.to_string()),
            _ => None,
        })
        .collect()
}

/// The UID of a FETCH response, when it carried one.
fn uid_of(items: &[MessageDataItem<'static>]) -> Option<u32> {
    items.iter().find_map(|item| match item {
        MessageDataItem::Uid(uid) => Some(uid.get()),
        _ => None,
    })
}

/// A day as `SENTSINCE` and `SENTBEFORE` compare it.
fn imap_date(instant: Timestamp) -> Result<NaiveDate, BridgeError> {
    let date = instant.to_zoned_datetime(TimeZone::UTC).date();
    chrono::NaiveDate::from_ymd_opt(
        i32::from(date.year()),
        date.month() as u32,
        date.day() as u32,
    )
    .and_then(|date| NaiveDate::try_from(date).ok())
    .ok_or_else(|| BridgeError::from(format!("No IMAP date for {instant}")))
}

/// The UTC day an instant falls on, counted from the epoch's.
fn epoch_day(instant: Timestamp) -> i64 {
    instant.as_second().div_euclid(SECONDS_A_DAY)
}

/// Opens a session on `url` and authenticates it, for a caller that will
/// hold it across calls.
pub fn open<H: Host>(
    client: &mut Client<H>,
    url: &Url,
    auth: &Auth,
) -> Result<ImapState, BridgeError> {
    let mut state = ImapState::new(url);
    ImapSession::bind(client, &mut state).connect(auth)?;

    Ok(state)
}

/// The account's mailboxes, with the roles their attributes mark.
///
/// The roster alone: the session lasts the pass, so each mailbox is
/// listed when its turn comes.
pub fn list_mailboxes<H: Host>(
    session: &mut ImapSession<'_, H>,
) -> Result<Vec<MailboxEntry>, BridgeError> {
    Ok(session
        .list()?
        .into_iter()
        .map(|(name, attributes)| MailboxEntry {
            role: role_of(&name, &attributes),
            label: name.clone(),
            name,
        })
        .collect())
}

/// The role a mailbox's RFC 6154 attributes give it, in pimdir's role
/// vocabulary (the attribute lowercased), `inbox` for the mailbox RFC 3501
/// names `INBOX` whatever its case, empty where it carries none.
fn role_of(name: &str, attributes: &[FlagNameAttribute<'static>]) -> String {
    if name.eq_ignore_ascii_case("INBOX") {
        return String::from("inbox");
    }
    const ROLES: [&str; 8] = [
        "trash",
        "sent",
        "drafts",
        "junk",
        "archive",
        "all",
        "flagged",
        "important",
    ];
    attributes
        .iter()
        .find_map(|held| {
            let held = held.to_string();
            let named = held.strip_prefix('\\')?.to_string();
            ROLES
                .iter()
                .find(|role| role.eq_ignore_ascii_case(&named))
                .map(|role| String::from(*role))
        })
        .unwrap_or_default()
}

/// What a QRESYNC `SELECT` reported moved since the checkpoint.
struct Delta {
    /// The UIDs whose markers moved, or that arrived.
    changed: Vec<u32>,
    /// The UIDs the server reported expunged.
    vanished: Vec<String>,
    /// The `(UIDVALIDITY, HIGHESTMODSEQ)` pair the next delta lists from.
    checkpoint: String,
}

/// The cursor a mailbox resumes from, as the two numbers it is.
///
/// Text rather than bytes because the store keeps a checkpoint as text,
/// and two decimal numbers behind a colon read the same in a log as they
/// do in the column.
fn encode_cursor(uid_validity: u32, highest_mod_seq: u64) -> String {
    format!("{uid_validity}:{highest_mod_seq}")
}

/// The inverse of [`encode_cursor`]; [`None`] for anything it did not
/// write, which is what a store written by an earlier version holds.
fn decode_cursor(cursor: &str) -> Option<(u32, u64)> {
    let (validity, modseq) = cursor.split_once(':')?;

    Some((validity.parse().ok()?, modseq.parse().ok()?))
}

#[cfg(test)]
mod tests;
