//! # Relocation without MOVE
//!
//! One message relocated into another mailbox of a server without MOVE
//! (RFC 6851): COPY, then the disposal a delete makes. The COPY is skipped
//! when the target holds the message's `Message-ID` already, as a
//! relocation run again after its answer was lost finds it, stating no
//! UID.
//!
//! An app-owned coroutine: the order of its commands and what each answer
//! decides are the app's, its I/O the catalogue's.

use core::num::NonZeroU32;

use io_free::io::Io;
use io_imap::{
    client::{ImapSession as ImapCommands, error::ImapClientError},
    coroutine::ImapIo,
    rfc3501::{
        copy::{ImapCopyUid, ImapMessageCopyOptions, imap_message_copy},
        examine::{ImapMailboxExamineOptions, imap_mailbox_examine},
        fetch::{ImapMessageFetchOptions, imap_message_fetch},
        search::{ImapMessageSearchOptions, imap_message_search},
        select::{ImapMailboxSelectOptions, imap_mailbox_select},
        store::{ImapMessageStoreOptions, imap_message_store_silent},
    },
    rfc4315::expunge_uid::imap_message_expunge_uid,
    types::{
        flag::{Flag, StoreType},
        mailbox::Mailbox,
        sequence::SequenceSet,
    },
};
use log::debug;

use crate::{
    error::{BridgeError, chain, host_failure},
    mail::imap::{
        Access, Cache, Disposal, WriteFailure, copy_owed, examine_failure, examined, header,
        header_items, leaves_out_of_step, message_id_search, observe, refuses_as_it_stands,
        taken_fetch, unread_check, whole,
    },
};

/// What a relocation without MOVE is asked.
pub struct ImapRelocate {
    /// The mailbox the message leaves.
    pub mailbox: String,
    /// [`Self::mailbox`] as a command takes it.
    pub source: Mailbox<'static>,
    /// The UID of the message there.
    pub uid: u32,
    /// [`Self::uid`] as a command takes it.
    pub set: SequenceSet,
    /// The mailbox the message goes to.
    pub target: String,
    /// [`Self::target`] as a command takes it.
    pub into: Mailbox<'static>,
    /// How the server disposes of the message left behind.
    pub disposal: Disposal,
}

/// What a relocation finds open on the connection and leaves so: the
/// mailbox open and how, and what was read of the one last examined.
pub struct ImapOpened<'a> {
    pub selected: &'a mut Option<(String, Access)>,
    pub cache: &'a mut Option<Cache>,
}

/// A relocation that failed, by the kind of command that did.
#[derive(Debug)]
pub enum ImapRelocateError {
    /// A SELECT or an EXAMINE failed.
    Open(ImapClientError),
    /// A header FETCH or a SEARCH failed.
    Read(ImapClientError),
    /// A COPY, a STORE or an EXPUNGE failed.
    Write(ImapClientError),
    /// An answer was read in part, or a value is none IMAP spells.
    Unread(BridgeError),
}

impl ImapRelocateError {
    /// The failure as the bridge reads it, and whether it leaves the
    /// connection out of step ([`leaves_out_of_step`]).
    ///
    /// The wire's failure is the host's own error. A mailbox refused is
    /// [`examine_failure`]'s; a write refused as it stands is
    /// [`BridgeError::refused`] ([`refuses_as_it_stands`]).
    pub fn bridge(&self) -> (BridgeError, bool) {
        let (err, bridge) = match self {
            Self::Unread(err) => return (err.clone(), false),
            Self::Open(err) => (err, examine_failure(err)),
            Self::Read(err) => (err, chain(err).into()),
            Self::Write(err) => (
                err,
                BridgeError {
                    message: chain(err),
                    refused: err.no().is_some_and(refuses_as_it_stands),
                    ..Default::default()
                },
            ),
        };
        let out_of_step = leaves_out_of_step(err);
        match host_failure(err) {
            Some(wire) => (wire.clone(), out_of_step),
            None => (bridge, out_of_step),
        }
    }
}

/// Relocates one message without MOVE, answering the `COPYUID` its COPY
/// states, none when the COPY was skipped or states none.
///
/// Selects the mailbox it leaves, reads the `Message-ID` of the message,
/// and searches the target for it; copies it unless found there; then
/// marks it `\Deleted`, and expunges that one message where the server
/// can ([`Disposal::Expunge`]). A message naming no `Message-ID`, or whose
/// header the server refuses, is always copied.
pub async fn imap_relocate<V: ImapIo>(
    io: Io<V>,
    imap: &mut ImapCommands,
    opened: ImapOpened<'_>,
    relocate: ImapRelocate,
) -> Result<Option<ImapCopyUid>, ImapRelocateError> {
    let ImapOpened { selected, cache } = opened;
    let ImapRelocate {
        mailbox,
        source,
        uid,
        set,
        target,
        into,
        disposal,
    } = relocate;

    select(io, imap, selected, cache, &mailbox, &source).await?;

    let options = ImapMessageFetchOptions {
        uid: true,
        ..Default::default()
    };
    let fetch = imap_message_fetch(io, imap.handle, set.clone(), header_items(), options);
    let id = match imap.run(fetch).await {
        Ok(fetched) => {
            let (fetched, skipped) = taken_fetch(fetched);
            let headers: Vec<_> = fetched
                .into_values()
                .filter_map(|items| header(items.into_inner()))
                .collect();
            let read = |asked| headers.iter().any(|(read, _)| *read == asked);
            unread_check(&[uid], skipped, read).map_err(ImapRelocateError::Unread)?;
            headers
                .into_iter()
                .next()
                .and_then(|(_, header)| header.summary.message_id)
        }
        Err(err) => match err.no() {
            Some(text) => {
                debug!("{mailbox}: header of {:?} refused: {text}", [uid]);
                None
            }
            None => return Err(ImapRelocateError::Read(err)),
        },
    };

    let found = match &id {
        Some(id) => {
            *selected = None;
            let options = ImapMailboxExamineOptions::default();
            let examine = imap_mailbox_examine(io, imap.handle, into.clone(), options);
            let data = imap.run(examine).await.map_err(ImapRelocateError::Open)?;
            let data = examined(data).map_err(ImapRelocateError::Unread)?;
            *selected = Some((target.clone(), Access::Read));
            observe(cache, &target, &data);

            let criteria = message_id_search(id).map_err(ImapRelocateError::Unread)?;
            let options = ImapMessageSearchOptions { uid: true };
            let search = imap_message_search(io, imap.handle, criteria, options);
            let found = imap.run(search).await.map_err(ImapRelocateError::Read)?;
            whole(found, "UID SEARCH")
                .map_err(ImapRelocateError::Unread)?
                .into_iter()
                .map(NonZeroU32::get)
                .collect()
        }
        None => Vec::new(),
    };

    let copied = match copy_owed(id.as_deref(), &found) {
        false => None,
        true => {
            select(io, imap, selected, cache, &mailbox, &source).await?;
            let options = ImapMessageCopyOptions { uid: true };
            let copy = imap_message_copy(io, imap.handle, set.clone(), into, options);
            imap.run(copy).await.map_err(ImapRelocateError::Write)?
        }
    };

    select(io, imap, selected, cache, &mailbox, &source).await?;
    let options = ImapMessageStoreOptions { uid: true };
    let deleted = vec![Flag::Deleted];
    let store = imap_message_store_silent(
        io,
        imap.handle,
        set.clone(),
        StoreType::Add,
        deleted,
        options,
    );
    imap.run(store).await.map_err(ImapRelocateError::Write)?;

    if disposal == Disposal::Expunge {
        let expunge = imap_message_expunge_uid(io, imap.handle, set);
        imap.run(expunge).await.map_err(ImapRelocateError::Write)?;
    }

    Ok(copied)
}

/// SELECTs `mailbox` for writing unless it already is, nothing recorded
/// open nor cached until the server says it is.
async fn select<V: ImapIo>(
    io: Io<V>,
    imap: &mut ImapCommands,
    selected: &mut Option<(String, Access)>,
    cache: &mut Option<Cache>,
    mailbox: &str,
    name: &Mailbox<'static>,
) -> Result<(), ImapRelocateError> {
    if matches!(selected, Some((open, Access::Write)) if open == mailbox) {
        return Ok(());
    }

    *selected = None;
    *cache = None;
    let options = ImapMailboxSelectOptions::default();
    let select = imap_mailbox_select(io, imap.handle, name.clone(), options);
    imap.run(select).await.map_err(ImapRelocateError::Open)?;
    *selected = Some((mailbox.to_string(), Access::Write));

    Ok(())
}

#[cfg(test)]
mod tests {
    use core::{future::Future, pin::pin};

    use io_free::{
        buffer::{Handle, ReadBuffer},
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_imap::{
        client::{ImapSession as ImapCommands, error::ImapClientError},
        coroutine::{IMAP_TAG_LEN, Imap, ImapOutput, ImapYield},
        send::{ImapCommandError, ImapCommandFailure, ImapSendError},
    };
    use io_net::{NetAnswer, NetError, NetOutput, NetYield};

    use crate::{
        error::BridgeError,
        mail::imap::{
            Access, Cache, Disposal, MAILBOX_REFUSED, assigned, mailbox_name,
            relocate::{ImapOpened, ImapRelocate, ImapRelocateError, imap_relocate},
            uids,
        },
    };

    /// The header fields of the message relocated.
    const HEADER: &str = "Message-ID: <m1@example.org>\r\nSubject: hi\r\n\r\n";

    /// The EXAMINE of a target holding five messages.
    const EXAMINED: &str = "* 5 EXISTS\r\n* OK [UIDVALIDITY 7] ok\r\n\
        * OK [UIDNEXT 6] ok\r\nTAG OK [READ-ONLY] done\r\n";

    /// The header FETCH answer of message 1 holding `fields`.
    fn fetched(fields: &str) -> String {
        format!(
            "* 1 FETCH (UID 1 FLAGS (\\Seen) RFC822.SIZE 120 \
             INTERNALDATE \"01-Dec-2026 10:00:00 +0000\" \
             BODY[HEADER.FIELDS (MESSAGE-ID SUBJECT)] {{{}}}\r\n{fields})\r\n\
             TAG OK done\r\n",
            fields.len()
        )
    }

    /// Message 1 of INBOX relocated to Archive, disposed as `disposal`.
    fn relocation(disposal: Disposal) -> ImapRelocate {
        ImapRelocate {
            mailbox: "INBOX".into(),
            source: mailbox_name("INBOX").unwrap(),
            uid: 1,
            set: uids("1").unwrap(),
            target: "Archive".into(),
            into: mailbox_name("Archive").unwrap(),
            disposal,
        }
    }

    /// What the connection holds open, and what was read of it.
    #[derive(Default)]
    struct Opened {
        selected: Option<(String, Access)>,
        cache: Option<Cache>,
    }

    /// Runs `coroutine` by hand: the n-th command it writes, tagged `An`,
    /// must start as the n-th line of `exchange` says, and reads the reply
    /// beside it, `TAG` standing for its tag.
    fn drive<F: Future>(coroutine: F, exchange: &[(&str, &str)]) -> F::Output {
        let mut buffer = ReadBuffer::new(64 * 1024, 1024 * 1024);
        let coroutine = pin!(coroutine);
        let mut pump = Pump::<Imap, _, _>::new(coroutine, &mut buffer);
        let mut steps = exchange.iter();
        let mut tags = 0u64;
        let mut reply = Vec::new();

        loop {
            let (request, mut answer) = match pump.resume() {
                PumpState::Yielded { request, answer } => (request, answer),
                PumpState::Complete(output) => {
                    assert!(steps.next().is_none(), "a command left unsent");
                    break output;
                }
            };

            match request {
                ImapYield::Random(len) => {
                    assert_eq!(len, IMAP_TAG_LEN);
                    tags += 1;
                    let tag = tags.to_be_bytes().to_vec();
                    answer.reply(ImapOutput::Random(Ok(tag)));
                }
                ImapYield::Net(NetYield::Write(params)) => {
                    let (command, answered) = steps.next().expect("a command past the script");
                    let written = String::from_utf8_lossy(&params.bytes);
                    let expected = format!("A{tags} {command}");
                    assert!(written.starts_with(&expected), "{written:?}");
                    reply = answered.replace("TAG", &format!("A{tags}")).into_bytes();
                    answer.reply(ImapOutput::Net(NetOutput::Write(Ok(()))));
                }
                ImapYield::Net(NetYield::Read(params)) => {
                    let spare = answer.spare(params.handle).expect("room to read");
                    let n = reply.len().min(spare.len());
                    spare[..n].copy_from_slice(&reply[..n]);
                    reply.drain(..n);
                    answer.filled(params.handle, n);
                }
                ImapYield::Net(_) => panic!("a network request no command makes"),
            }
        }
    }

    /// Runs the relocation of `relocate` from `opened` against `exchange`.
    fn relocate(
        opened: &mut Opened,
        relocate: ImapRelocate,
        exchange: &[(&str, &str)],
    ) -> Result<Option<String>, ImapRelocateError> {
        let mut imap = ImapCommands::new(Handle(0));
        let Opened { selected, cache } = opened;
        let opened = ImapOpened { selected, cache };
        let coroutine = imap_relocate(Io::<Imap>::new(), &mut imap, opened, relocate);
        let copied = drive(coroutine, exchange)?;
        Ok(copied.and_then(|code| assigned(&code, "1")))
    }

    /// A message the target lacks is copied, then marked `\Deleted` and
    /// expunged alone, and the relocation answers the UID its `COPYUID`
    /// states (pimdir SYNC §4); the mailbox it left stays selected.
    #[test]
    fn a_relocation_without_move_copies_a_message_the_target_lacks() {
        let mut opened = Opened::default();
        let header = fetched(HEADER);
        let exchange = [
            (
                "SELECT INBOX\r\n",
                "* 1 EXISTS\r\nTAG OK [READ-WRITE] done\r\n",
            ),
            (
                "UID FETCH 1 (UID FLAGS RFC822.SIZE INTERNALDATE BODY.PEEK[HEADER.FIELDS",
                &header,
            ),
            ("EXAMINE Archive\r\n", EXAMINED),
            (
                "UID SEARCH HEADER MESSAGE-ID",
                "* SEARCH\r\nTAG OK done\r\n",
            ),
            (
                "SELECT INBOX\r\n",
                "* 1 EXISTS\r\nTAG OK [READ-WRITE] done\r\n",
            ),
            ("UID COPY 1 Archive\r\n", "TAG OK [COPYUID 7 1 6] done\r\n"),
            (
                "UID STORE 1 +FLAGS.SILENT (\\Deleted)\r\n",
                "TAG OK done\r\n",
            ),
            ("UID EXPUNGE 1\r\n", "* 1 EXPUNGE\r\nTAG OK done\r\n"),
        ];

        let copied = relocate(&mut opened, relocation(Disposal::Expunge), &exchange);

        assert_eq!(copied.unwrap(), Some("6".into()));
        assert_eq!(opened.selected, Some(("INBOX".into(), Access::Write)));
        assert!(opened.cache.is_none(), "a write moves what a read cached");
    }

    /// A relocation run again after its answer was lost finds its copy in
    /// the target by its `Message-ID`, and makes no second; a server
    /// without UIDPLUS leaves the message marked, expunging nothing.
    #[test]
    fn a_relocation_run_again_files_one_copy() {
        let mut opened = Opened::default();
        let header = fetched(HEADER);
        let exchange = [
            ("SELECT INBOX\r\n", "TAG OK [READ-WRITE] done\r\n"),
            ("UID FETCH 1 (", &header),
            ("EXAMINE Archive\r\n", EXAMINED),
            (
                "UID SEARCH HEADER MESSAGE-ID <m1@example.org>\r\n",
                "* SEARCH 5\r\nTAG OK done\r\n",
            ),
            ("SELECT INBOX\r\n", "TAG OK [READ-WRITE] done\r\n"),
            (
                "UID STORE 1 +FLAGS.SILENT (\\Deleted)\r\n",
                "TAG OK done\r\n",
            ),
        ];

        let copied = relocate(&mut opened, relocation(Disposal::Mark), &exchange);

        assert_eq!(copied.unwrap(), None, "no COPYUID to state");
    }

    /// A message naming no `Message-ID` cannot be found in the target, so
    /// it is copied unsearched; a mailbox selected already is not again.
    #[test]
    fn a_message_naming_no_message_id_is_copied_unsearched() {
        let mut opened = Opened {
            selected: Some(("INBOX".into(), Access::Write)),
            cache: None,
        };
        let header = fetched("Subject: hi\r\n\r\n");
        let exchange = [
            ("UID FETCH 1 (", header.as_str()),
            ("UID COPY 1 Archive\r\n", "TAG OK done\r\n"),
            (
                "UID STORE 1 +FLAGS.SILENT (\\Deleted)\r\n",
                "TAG OK done\r\n",
            ),
        ];

        let copied = relocate(&mut opened, relocation(Disposal::Mark), &exchange);

        assert_eq!(copied.unwrap(), None);
    }

    /// Gmail refuses the header of a message with `NO`, naming nothing:
    /// its `Message-ID` unread, the message is copied unsearched.
    #[test]
    fn a_header_refused_is_copied_unsearched() {
        let mut opened = Opened::default();
        let exchange = [
            ("SELECT INBOX\r\n", "TAG OK [READ-WRITE] done\r\n"),
            (
                "UID FETCH 1 (",
                "TAG NO Some messages could not be FETCHed\r\n",
            ),
            ("UID COPY 1 Archive\r\n", "TAG OK [COPYUID 7 1 9] done\r\n"),
            (
                "UID STORE 1 +FLAGS.SILENT (\\Deleted)\r\n",
                "TAG OK done\r\n",
            ),
            ("UID EXPUNGE 1\r\n", "TAG OK done\r\n"),
        ];

        let copied = relocate(&mut opened, relocation(Disposal::Expunge), &exchange);

        assert_eq!(copied.unwrap(), Some("9".into()));
    }

    /// A mailbox the server refuses to open fails the relocation as a
    /// mailbox refused, nothing recorded open, the connection in step.
    #[test]
    fn a_mailbox_refused_fails_the_relocation_before_any_write() {
        let mut opened = Opened {
            selected: Some(("Archive".into(), Access::Read)),
            cache: None,
        };
        let exchange = [(
            "SELECT INBOX\r\n",
            "TAG NO [NONEXISTENT] Mailbox does not exist\r\n",
        )];

        let err = relocate(&mut opened, relocation(Disposal::Mark), &exchange).unwrap_err();

        let (err, out_of_step) = err.bridge();
        assert_eq!(err.status, Some(MAILBOX_REFUSED), "{}", err.message);
        assert!(!out_of_step);
        assert!(opened.selected.is_none());
    }

    /// A COPY refused as it stands is a refusal the push answers `Refused`,
    /// and nothing is marked `\Deleted`: the message stays where it is.
    #[test]
    fn a_copy_refused_as_it_stands_marks_nothing() {
        let mut opened = Opened::default();
        let header = fetched("Subject: hi\r\n\r\n");
        let exchange = [
            ("SELECT INBOX\r\n", "TAG OK [READ-WRITE] done\r\n"),
            ("UID FETCH 1 (", header.as_str()),
            (
                "UID COPY 1 Archive\r\n",
                "TAG NO [CANNOT] Archive takes no message\r\n",
            ),
        ];

        let err = relocate(&mut opened, relocation(Disposal::Expunge), &exchange).unwrap_err();

        let (err, out_of_step) = err.bridge();
        assert!(err.refused, "{}", err.message);
        assert!(!out_of_step);
    }

    /// A command the wire failed under fails the relocation with the host's
    /// own error, and leaves the connection out of step, to open again.
    #[test]
    fn a_relocation_the_wire_failed_opens_the_connection_again() {
        let lost = BridgeError::from("Transport read failed: SocketException: Connection reset");
        let send = ImapSendError::Net(NetError::failed(lost));
        let failure = ImapCommandFailure::Send(send);
        let command = ImapCommandError {
            command: "UID STORE",
            failure,
        };
        let err = ImapRelocateError::Write(ImapClientError::Command(command));

        let (err, out_of_step) = err.bridge();

        assert!(err.message.starts_with("Transport read failed"));
        assert!(out_of_step);
    }
}
