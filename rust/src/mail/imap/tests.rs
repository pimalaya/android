//! # IMAP tests
//!
//! The pure decisions of the IMAP session over hand-built io-imap values;
//! the floor's walk is driven by hand in src/mail/imap/floor/tests.rs.

use core::num::NonZeroU32;
use std::collections::{BTreeMap, HashMap};

use io_free::buffer::HostBuffers;
use io_imap::{
    client::error::ImapClientError,
    rfc3501::{
        copy::ImapCopyUid, examine::ExamineData, fetch::ImapMessageFetchError,
        fetch_stream_batch::ImapMessageFetchStreamBatchError, select::ImapMailboxSelectFetch,
    },
    send::{
        ImapCommandError, ImapCommandFailure, ImapCommandOutput, ImapFetchPartial, ImapSendError,
        ImapStatusError,
    },
    types::{
        core::{Atom, NString, Vec1},
        extensions::enable::CapabilityEnable,
        fetch::{MessageDataItem, Section},
        flag::{Flag, FlagFetch},
        response::{Code, CodeOther, StatusKind},
        search::SearchKey,
        secret::Secret,
    },
};
use io_net::NetError;
use io_pimdir::summary::mail::PimdirMailSummary;
use jiff::{SignedDuration, Timestamp};
use url::Url;

use crate::{
    error::BridgeError,
    mail::{
        imap::{
            Access, BODY_BATCH, Capability, Disposal, Fetched, Header, ImapState, MAILBOX_REFUSED,
            MAX_MESSAGE_SIZE, Owed, Refusal, Relocation, WriteFailure, assigned, batches,
            copy_owed, delta_of, disposal, examine_failure, examined, header, known_headers,
            leaves_out_of_step, literal_bound, owed_enumeration, qresync_kept, qresync_taken,
            refusal_of, refuses_as_it_stands, relocation, settled, sizes_of, sort_criteria,
            split_refused, unread_check, whole,
        },
        listing::Floor,
    },
};

/// The instant `days` days and `hours` hours before 1 October 2026.
fn back(days: i64, hours: i64) -> String {
    let top: Timestamp = "2026-10-01T00:00:00Z".parse().unwrap();
    top.checked_sub(SignedDuration::from_hours(24 * days + hours))
        .unwrap()
        .to_string()
}

fn state(capabilities: Vec<Capability<'static>>) -> ImapState {
    let mut state = ImapState::new(&Url::parse("imaps://jane@example.org").unwrap());
    state.capabilities = capabilities;
    state
}

#[test]
fn a_body_is_bounded_by_twice_its_declared_size() {
    assert_eq!(literal_bound(0), 64 * 1024);
    assert_eq!(literal_bound(1_000_000), 2_000_000 + 64 * 1024);
    assert_eq!(literal_bound(u64::MAX), MAX_MESSAGE_SIZE);
}

#[test]
fn batches_hold_fifty_messages_or_twelve_megabytes() {
    let uids: Vec<u32> = (1..=120).collect();
    let mut sizes: HashMap<u32, u64> = uids.iter().map(|uid| (*uid, 10_000)).collect();
    sizes.insert(60, 20 * 1024 * 1024);
    sizes.remove(&70);
    sizes.insert(80, 7 * 1024 * 1024);
    sizes.insert(81, 7 * 1024 * 1024);

    let cut = batches(&uids, &sizes);
    let lengths: Vec<usize> = cut.iter().map(Vec::len).collect();
    assert_eq!(cut[0].len(), BODY_BATCH);
    assert_eq!(
        cut[1],
        (51..=59).collect::<Vec<_>>(),
        "cut before the large one"
    );
    assert_eq!(cut[2], vec![60], "a message past the bytes alone");
    assert!(
        cut.iter().all(|batch| !batch.contains(&70)),
        "gone, no size"
    );
    assert!(
        cut.iter()
            .all(|batch| !(batch.contains(&80) && batch.contains(&81))),
        "two of 7 MB do not share a batch"
    );
    assert_eq!(lengths.iter().sum::<usize>(), 119);
}

#[test]
fn a_server_with_move_relocates_in_one_command() {
    let capabilities = [Capability::Move, Capability::UidPlus];
    assert_eq!(relocation(&capabilities), Relocation::Move);
}

#[test]
fn a_server_without_move_copies_then_disposes() {
    assert_eq!(
        relocation(&[Capability::UidPlus]),
        Relocation::CopyThenDispose
    );
    assert_eq!(relocation(&[]), Relocation::CopyThenDispose);
}

#[test]
fn only_uidplus_expunges_one_message() {
    assert_eq!(disposal(&[Capability::UidPlus]), Disposal::Expunge);
    assert_eq!(
        disposal(&[Capability::Move]),
        Disposal::Mark,
        "a plain EXPUNGE would take every message marked"
    );
}

#[test]
fn a_fetched_header_block_names_the_member() {
    let fields = b"Date: Wed, 07 Oct 2026 10:00:00 +0200\r\n\
From: =?UTF-8?Q?Ren=C3=A9?= <Rene@Example.org>\r\n\
Subject: Hello\r\n\
Message-ID: <m1@example.org>\r\n\
Content-Type: multipart/mixed; boundary=x\r\n\r\n"
        .to_vec();
    let items = vec![
        MessageDataItem::Uid(NonZeroU32::new(42).unwrap()),
        MessageDataItem::Flags(vec![FlagFetch::Flag(Flag::Seen)]),
        MessageDataItem::Rfc822Size(1234),
        MessageDataItem::BodyExt {
            section: Some(Section::Header(None)),
            origin: None,
            data: NString::try_from(fields).unwrap(),
        },
    ];

    let (uid, header) = header(items).expect("a UID names a member");
    assert_eq!(uid, 42, "the UID is the identity, as ever");
    assert_eq!(header.flags, vec![String::from("\\Seen")]);
    assert_eq!(header.received, None, "no INTERNALDATE fetched");
    let summary = header.summary;
    assert_eq!(summary.date.as_deref(), Some("2026-10-07T08:00:00Z"));
    assert_eq!(summary.subject, "Hello");
    assert_eq!(summary.sender.as_deref(), Some("rene@example.org"));
    assert_eq!(summary.sender_name.as_deref(), Some("René"));
    assert_eq!(summary.size, Some(1234));
    assert_eq!(
        summary.attachment,
        Some(true),
        "multipart/mixed, without the body"
    );
}

/// A `NO` status of `kind` naming `code`, as io-imap reads one.
fn status(kind: StatusKind, code: Option<Code<'static>>, text: &str) -> ImapStatusError {
    ImapStatusError {
        kind,
        code,
        text: text.into(),
    }
}

/// A command `command` failing as `failure` says.
fn failed(command: &'static str, failure: ImapCommandFailure) -> ImapClientError {
    ImapClientError::Command(ImapCommandError { command, failure })
}

/// A command the server answered `NO`, with `text`.
fn no(command: &'static str, text: &str) -> ImapClientError {
    let refused = status(StatusKind::No, None, text);
    failed(command, ImapCommandFailure::No(Box::new(refused)))
}

/// A command the transport failed under, as the app's net module fails
/// one: the bridge's error inside io-net's.
fn wire(command: &'static str) -> ImapClientError {
    let lost = BridgeError::from("Transport read failed: SocketException: Connection reset");
    let send = ImapSendError::Net(NetError::failed(lost));
    failed(command, ImapCommandFailure::Send(send))
}

/// An answer holding `data`, `skipped` responses unread.
fn output<T>(data: T, skipped: usize) -> ImapCommandOutput<T> {
    ImapCommandOutput {
        data,
        alerts: Vec::new(),
        skipped: (0..skipped)
            .map(|_| Secret::new(Box::from(&b"* 99 FETCH (UID 99)"[..])))
            .collect(),
        partial: Vec::new(),
    }
}

/// The items of a FETCH line naming `uid`, `items` after its UID.
fn line(uid: u32, items: Vec<MessageDataItem<'static>>) -> Vec1<MessageDataItem<'static>> {
    let mut all = vec![MessageDataItem::Uid(NonZeroU32::new(uid).unwrap())];
    all.extend(items);
    Vec1::try_from(all).unwrap()
}

/// What an EXAMINE of a mailbox of `exists` messages states, under
/// UIDVALIDITY 7, UIDNEXT `uid_next` and HIGHESTMODSEQ `modseq`.
fn examined_as(exists: u32, uid_next: u32, modseq: Option<u64>) -> ExamineData {
    ExamineData {
        exists: Some(exists),
        uid_next: NonZeroU32::new(uid_next),
        uid_validity: NonZeroU32::new(7),
        highest_mod_seq: modseq,
        ..Default::default()
    }
}

#[test]
fn a_mailbox_the_server_refuses_to_open_is_told_from_a_failure() {
    for text in [
        "Unknown Mailbox: pimalaya-e2e-1 (Failure)",
        "neverest-live-1 doesn't exist.",
        "Mailbox does not exist",
    ] {
        let err = examine_failure(&no("EXAMINE", text));

        assert_eq!(err.status, Some(MAILBOX_REFUSED), "{text}");
        assert!(
            err.message.contains("EXAMINE failed: NO"),
            "{}",
            err.message
        );
    }

    let bye = failed("EXAMINE", ImapCommandFailure::Bye("going away".into()));
    assert_eq!(
        examine_failure(&bye).status,
        None,
        "a closed session is no refusal"
    );
    let bad = status(StatusKind::Bad, None, "what");
    let bad = failed("SELECT", ImapCommandFailure::Bad(Box::new(bad)));
    assert_eq!(examine_failure(&bad).status, None);
}

/// Gmail still names a message gone meanwhile in a search, then refuses
/// the header FETCH holding it with `NO`, naming none: the set is asked
/// again in halves down to the message, which alone reads as gone.
#[test]
fn a_header_fetch_refused_for_a_gone_message_reads_the_others() {
    let uids: Vec<u32> = (1..=60).rev().collect();
    let (newer, older) = split_refused(&uids).unwrap();
    assert_eq!((newer.len(), older.len()), (30, 30));
    assert_eq!((newer[0], older[0]), (60, 30));

    assert_eq!(split_refused(&[7, 6]), Some((&[7][..], &[6][..])));
    assert_eq!(split_refused(&[55]), None, "a UID alone is gone");
    assert_eq!(split_refused(&[]), None);
}

/// A floor's `UID SORT` asks a day of margin above the ceiling and the
/// window's days below it, below now without a ceiling, and every message
/// without either.
#[test]
fn a_sort_window_is_dated_by_day_around_its_ceiling() {
    let now: Timestamp = "2026-12-14T10:00:00Z".parse().unwrap();
    let days = |criteria: Vec1<SearchKey<'static>>| -> Vec<String> {
        criteria
            .into_iter()
            .map(|key| match key {
                SearchKey::SentBefore(day) => format!("before {}", day.as_ref()),
                SearchKey::SentSince(day) => format!("since {}", day.as_ref()),
                SearchKey::All => String::from("all"),
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    };

    let window = sort_criteria(Some("2026-10-01T00:00:00Z"), Some(90), now).unwrap();
    assert_eq!(days(window), ["before 2026-10-02", "since 2026-07-03"]);

    let open = sort_criteria(None, Some(365), now).unwrap();
    assert_eq!(days(open), ["since 2025-12-14"]);

    let all = sort_criteria(Some("2026-10-01T00:00:00Z"), None, now).unwrap();
    assert_eq!(days(all), ["before 2026-10-02"]);

    assert_eq!(days(sort_criteria(None, None, now).unwrap()), ["all"]);
}

/// The header fields a session's cache holds are taken from it, only the
/// others fetched: a floor's reads are not read again by its widening nor
/// by the round after it.
#[test]
fn headers_held_are_not_read_again() {
    let header = |subject: &str| Header {
        flags: Vec::new(),
        summary: PimdirMailSummary {
            subject: subject.into(),
            ..Default::default()
        },
        received: None,
    };
    let mut state = state(Vec::new());
    state.observe("INBOX", &examined_as(30, 31, Some(9)));
    let cache = state.cache_of("INBOX", 7).unwrap();
    cache.headers.insert(3, header("three"));
    cache.headers.insert(1, header("one"));

    let (known, missing) = known_headers(Some(cache), &[4, 3, 2, 1]);
    assert_eq!(missing, [4, 2]);
    assert_eq!(known.len(), 2);
    assert_eq!(known[&3].summary.subject, "three");

    let (known, missing) = known_headers(None, &[4, 3]);
    assert!(known.is_empty());
    assert_eq!(missing, [4, 3], "no cache: every header fetched");
}

/// A sample settles once full, its last part holding nothing among the
/// newest dates and nothing received at or past its floor.
#[test]
fn without_sort_a_settled_sample_reads_two_chunks() {
    let at = |day: i64| back(day, 12);
    let mut floor = Floor::new(None, 50);
    for day in 0..50 {
        floor.offer(Some(&at(day)));
    }
    let older: Vec<Timestamp> = (50..100).map(|day| at(day).parse().unwrap()).collect();

    assert!(settled(&floor, false, &older));
    assert!(!settled(&floor, true, &older), "the part held newer dates");

    let mut imported = older.clone();
    imported.push(at(0).parse().unwrap());
    assert!(
        !settled(&floor, false, &imported),
        "received past the floor: an import may hide newer mail below"
    );

    let mut short = Floor::new(None, 50);
    short.offer(Some(&at(0)));
    assert!(!settled(&short, false, &older), "no floor yet");
}

/// What a session read of a mailbox outlives its EXAMINE while nothing
/// moved: a message in moves UIDNEXT, a marker HIGHESTMODSEQ, and the
/// header fields go too where the server states no HIGHESTMODSEQ.
#[test]
fn a_search_is_cached_until_the_mailbox_moves() {
    let mut state = state(Vec::new());
    let header = || Header {
        flags: Vec::new(),
        summary: PimdirMailSummary::default(),
        received: None,
    };
    let seed = |state: &mut ImapState| {
        let cache = state.cache_of("INBOX", 7).unwrap();
        cache.searched.insert("all".into(), vec![3, 2, 1]);
        cache.headers.insert(3, header());
    };

    state.observe("INBOX", &examined_as(30, 31, Some(9)));
    seed(&mut state);
    state.observe("INBOX", &examined_as(30, 31, Some(9)));
    let cache = state.cache_of("INBOX", 7).unwrap();
    assert_eq!(cache.searched.len(), 1, "searched once per scope");
    assert_eq!(cache.headers.len(), 1);
    assert!(state.cache_of("INBOX", 8).is_none(), "another UIDVALIDITY");
    assert!(state.cache_of("Archive", 7).is_none());

    state.observe("INBOX", &examined_as(31, 32, Some(9)));
    let cache = state.cache_of("INBOX", 7).unwrap();
    assert!(
        cache.searched.is_empty(),
        "a message arrived: searched again"
    );

    seed(&mut state);
    state.observe("INBOX", &examined_as(31, 32, Some(10)));
    let cache = state.cache_of("INBOX", 7).unwrap();
    assert!(cache.searched.is_empty() && cache.headers.is_empty());

    state.observe("INBOX", &examined_as(31, 32, None));
    seed(&mut state);
    state.observe("INBOX", &examined_as(31, 32, None));
    let cache = state.cache_of("INBOX", 7).unwrap();
    assert_eq!(cache.searched.len(), 1, "the UIDs stand");
    assert!(
        cache.headers.is_empty(),
        "no HIGHESTMODSEQ: a marker moving moves nothing in the stamp"
    );
}

/// A round `SENTSINCE` narrows hands every UID the mailbox holds on its
/// last page, an undated message's included, so the engine finds absent
/// only what that enumeration lacks (pimdir SYNC §4).
#[test]
fn a_narrowed_round_hands_every_uid_on_its_last_page() {
    assert_eq!(owed_enumeration(true, None, 30), Owed::Every);
    assert_eq!(owed_enumeration(true, Some("7:25"), 30), Owed::Nothing);
    assert_eq!(owed_enumeration(true, None, 0), Owed::Empty);
    assert_eq!(
        owed_enumeration(false, None, 30),
        Owed::Nothing,
        "no date filter"
    );
}

/// A roster lacking a line it could not read would drop that mailbox.
#[test]
fn a_roster_that_skipped_a_line_is_refused() {
    let roster = vec!["INBOX", "Archive"];

    assert_eq!(whole(output(roster.clone(), 0), "LIST").unwrap(), roster);
    let err = whole(output(roster, 1), "LIST").unwrap_err();
    assert_eq!(err.message, "IMAP LIST is not whole, responses unread: 1");
}

/// A round ends on what its search names: one that skipped a line names
/// too few, and what it lacks would read as gone.
#[test]
fn a_round_whose_search_skipped_a_line_is_refused() {
    let err = whole(output(vec![3, 2, 1], 1), "UID SEARCH").unwrap_err();
    assert_eq!(
        err.message,
        "IMAP UID SEARCH is not whole, responses unread: 1"
    );
}

/// A UID a page asked for and got no line for is gone, unless a line was
/// skipped: it may be that one's.
#[test]
fn a_header_line_unread_is_not_a_message_gone() {
    let read = |uid: u32| uid != 2;

    assert!(unread_check(&[1, 2, 3], 0, read).is_ok(), "2 is gone");
    assert!(
        unread_check(&[1, 3], 1, read).is_ok(),
        "every UID asked was read"
    );
    let err = unread_check(&[1, 2, 3], 1, read).unwrap_err();
    assert_eq!(
        err.message,
        "IMAP UID FETCH is not whole, responses unread: 1"
    );
}

/// A message with no size is gone to a body read, unless its line was
/// skipped.
#[test]
fn a_size_line_unread_is_not_a_message_gone() {
    let fetched: Fetched = BTreeMap::from([
        (
            NonZeroU32::new(1).unwrap(),
            line(1, vec![MessageDataItem::Rfc822Size(120)]),
        ),
        (
            NonZeroU32::new(2).unwrap(),
            line(2, vec![MessageDataItem::Rfc822Size(80)]),
        ),
        (
            NonZeroU32::new(3).unwrap(),
            Vec1::try_from(vec![MessageDataItem::Rfc822Size(9)]).unwrap(),
        ),
    ]);

    let sizes = sizes_of(fetched);
    assert_eq!(
        sizes,
        HashMap::from([(1, 120), (2, 80)]),
        "a line with no UID"
    );

    let asked = [1, 2, 9];
    assert!(unread_check(&asked, 0, |uid| sizes.contains_key(&uid)).is_ok());
    assert!(unread_check(&asked, 1, |uid| sizes.contains_key(&uid)).is_err());
}

/// A mailbox whose count was not read is not an empty one.
#[test]
fn a_mailbox_opened_without_its_count_is_not_empty() {
    let uncounted = ExamineData {
        exists: None,
        ..examined_as(0, 4, Some(9))
    };

    let err = examined(output(uncounted.clone(), 1)).unwrap_err();
    assert_eq!(
        err.message,
        "IMAP EXAMINE is not whole, responses unread: 1"
    );
    assert!(examined(output(uncounted, 0)).is_ok(), "no line skipped");
    assert!(examined(output(examined_as(3, 4, Some(9)), 1)).is_ok());
}

/// A QRESYNC reply that skipped a line hands what it read and keeps its
/// checkpoint, so the next delta asks again for what the line held; a
/// change read in part is left for the next delta too.
#[test]
fn a_delta_that_skipped_a_line_keeps_its_checkpoint() {
    let uid = |n: u32| NonZeroU32::new(n).unwrap();
    let validity = uid(7);
    let changed = |seq: u32, uid: u32| ImapMailboxSelectFetch {
        seq: NonZeroU32::new(seq).unwrap(),
        items: line(uid, vec![MessageDataItem::Flags(vec![])]),
    };
    let data = ExamineData {
        vanished_earlier: vec![uid(2)..=uid(2), uid(5)..=uid(6)],
        changed: vec![changed(3, 3)],
        ..examined_as(3, 4, Some(12))
    };

    let delta = delta_of("INBOX", &data, 0, validity, 9).unwrap();
    assert_eq!(delta.checkpoint, "7:12");

    let delta = delta_of("INBOX", &data, 1, validity, 9).unwrap();
    assert_eq!(delta.checkpoint, "7:9");
    assert_eq!(delta.vanished, ["2", "5", "6"]);
    assert_eq!(delta.changed, [3]);

    let rebuilt = NonZeroU32::new(8).unwrap();
    assert!(
        delta_of("INBOX", &data, 0, rebuilt, 9).is_none(),
        "a full round"
    );

    let mut selected = output(
        ExamineData {
            changed: vec![changed(3, 3), changed(4, 4)],
            ..data
        },
        0,
    );
    selected.partial.push(ImapFetchPartial {
        seq: NonZeroU32::new(4).unwrap(),
        uid: NonZeroU32::new(4),
        failed: Vec::new(),
    });
    let (data, unread) = qresync_taken(selected);
    let delta = delta_of("INBOX", &data, unread, validity, 9).unwrap();
    assert_eq!((delta.changed, delta.checkpoint), (vec![3], "7:9".into()));
}

/// A server answering `ENABLE` with a bare `OK` did not enable QRESYNC,
/// whatever it advertises: the delta is a full round (iCloud).
#[test]
fn qresync_not_named_enabled_is_not_used() {
    assert!(!qresync_kept(Ok(None)));
    assert!(!qresync_kept(Ok(Some(vec![CapabilityEnable::CondStore]))));
    assert!(
        !qresync_kept(Err("IMAP ENABLE failed: BAD unknown".into())),
        "a refused ENABLE costs the incremental round alone"
    );
}

/// QRESYNC named in the `ENABLED` answer, in any case, is used.
#[test]
fn qresync_named_enabled_is_used() {
    let qresync = CapabilityEnable::from(Atom::try_from("qresync").unwrap());
    assert!(qresync_kept(Ok(Some(vec![
        CapabilityEnable::CondStore,
        qresync
    ]))));
}

/// A batch the server refuses (`NO`, `BAD`) leaves the connection as it
/// stands: its messages are read one after another.
#[test]
fn a_refused_batch_is_read_one_message_after_another() {
    let batch = |err| ImapClientError::MessageFetchStreamBatch(err);
    for refused in [
        ImapMessageFetchStreamBatchError::No(status(StatusKind::No, None, "busy")),
        ImapMessageFetchStreamBatchError::Bad(status(StatusKind::Bad, None, "what")),
    ] {
        let (refusal, alone) = refusal_of(&batch(refused));
        assert!(matches!(refusal, Refusal::Refused(_)));
        assert!(!alone, "the next batch is streamed");
    }
}

/// A batch failing on a body announced past its bound leaves the rest of
/// its answer on the connection, which opens again before the batch is
/// read one message after another.
#[test]
fn an_imap_batch_failing_mid_answer_opens_the_connection_again() {
    let oversized = ImapMessageFetchStreamBatchError::LiteralTooLong {
        uid: 2,
        len: 10_000_000,
        max: 65_666,
    };
    let (refusal, alone) = refusal_of(&ImapClientError::MessageFetchStreamBatch(oversized));
    assert!(matches!(refusal, Refusal::OutOfStep(_)));
    assert!(!alone);
}

/// A batch naming no UID on its FETCH lines cannot tell its bodies apart:
/// every batch after it is read one message after another, on the
/// connection opened again too.
#[test]
fn an_imap_batch_naming_no_uid_is_read_one_message_after_another() {
    let uidless = ImapMessageFetchStreamBatchError::UidMissing;
    let (refusal, alone) = refusal_of(&ImapClientError::MessageFetchStreamBatch(uidless));
    assert!(matches!(refusal, Refusal::OutOfStep(_)));
    assert!(alone);

    let mut held = state(Vec::new());
    held.alone = true;
    held.out_of_step = true;
    let url = Url::parse(&held.url).unwrap();
    assert!(held.reopened(&url).alone);
}

/// A batch the disk fails mid-answer (the body module failing its file)
/// is no refusal of the batch: nothing more is read, and the connection,
/// left inside the answer, opens again before the next command.
#[test]
fn a_batch_the_disk_fails_opens_the_connection_again() {
    let disk = NetError::failed(BridgeError::from("Could not write `2`: No such file"));
    let err = ImapClientError::MessageFetchStreamBatch(ImapMessageFetchStreamBatchError::Net(disk));

    let (refusal, _) = refusal_of(&err);
    assert!(
        matches!(&refusal, Refusal::Failed(failed) if failed.message.starts_with("Could not write"))
    );
    assert!(leaves_out_of_step(&err));
}

/// A copy, a relocation or an append run again after its answer was lost
/// finds what it made by its `Message-ID`, and makes no second; a message
/// naming none cannot be found, so it always goes.
#[test]
fn a_copy_run_again_after_a_lost_answer_files_one_copy() {
    assert!(copy_owed(Some("m1@example.org"), &[]), "a first copy");
    assert!(
        !copy_owed(Some("m1@example.org"), &[101]),
        "the target holds it already"
    );
    assert!(copy_owed(None, &[]), "nothing to look for");
}

/// A write the server answers `NO` naming a rule the change breaks is
/// refused as it stands, for the push to answer `Refused` (pimdir SYNC §4);
/// one naming a state that passes, or no code, may land later.
#[test]
fn a_write_refused_as_it_stands_is_told_from_one_that_may_land() {
    let other = |code: &'static str| Some(Code::Other(CodeOther::unvalidated(code.as_bytes())));
    let cases = [
        (StatusKind::No, other("CANNOT"), true),
        (StatusKind::No, other("NOPERM"), true),
        (StatusKind::No, other("TOOBIG"), true),
        (StatusKind::No, Some(Code::Parse), true),
        (StatusKind::No, other("OVERQUOTA"), false),
        (StatusKind::No, other("INUSE"), false),
        (StatusKind::No, None, false),
        (StatusKind::Bad, Some(Code::Parse), false),
    ];

    for (kind, code, refused) in cases {
        let answer = format!("{kind:?} {code:?}");
        let failure = match kind {
            StatusKind::Bad => ImapCommandFailure::Bad(Box::new(status(kind, code, "x"))),
            _ => ImapCommandFailure::No(Box::new(status(kind, code, "x"))),
        };
        let err = failed("UID STORE", failure);
        assert_eq!(
            err.no().is_some_and(refuses_as_it_stands),
            refused,
            "{answer}"
        );
    }
}

/// A command whose answer was left part unread, or whose wire failed,
/// leaves its connection out of step, to open again signed in before the
/// next command; one the server refused read its answer whole.
#[test]
fn a_listing_left_part_unread_opens_the_connection_again() {
    let undecodable = ImapSendError::DecodingFailure(Secret::new(Box::from(&b"garbage"[..])));
    let cases = [
        (failed("LIST", ImapCommandFailure::Send(undecodable)), true),
        (failed("EXAMINE", ImapCommandFailure::MissingTagged), true),
        (
            failed("UID SEARCH", ImapCommandFailure::Bye("bye".into())),
            true,
        ),
        (wire("UID STORE"), true),
        (no("UID COPY", "try later"), false),
        (
            ImapClientError::MessageFetch(ImapMessageFetchError::MissingData),
            false,
        ),
    ];

    for (err, out_of_step) in cases {
        assert_eq!(leaves_out_of_step(&err), out_of_step, "{err}");
    }
}

/// A STORE, a COPY or an APPEND whose connection died before its answer
/// leaves it out of step: the next write runs on a connection opened
/// again and signed in, nothing selected nor cached.
#[test]
fn a_write_whose_connection_died_opens_it_again() {
    assert!(leaves_out_of_step(&wire("APPEND")));

    let mut held = state(vec![Capability::UidPlus]);
    held.out_of_step = true;
    held.selected = Some(("INBOX".into(), Access::Write));
    held.observe("INBOX", &examined_as(3, 4, Some(9)));
    assert!(held.stale());

    let url = Url::parse(&held.url).unwrap();
    let fresh = held.reopened(&url);
    assert!(!fresh.stale());
    assert!(fresh.selected.is_none() && fresh.cache.is_none());
    assert!(fresh.capabilities.is_empty(), "read again at sign-in");
    assert!(!fresh.alone);
}

/// A LIST whose answer could not be read to its end leaves the rest on
/// the connection: the session is stale until it opens again.
#[test]
fn a_list_left_part_unread_opens_the_connection_again() {
    let err = failed("LIST", ImapCommandFailure::Send(ImapSendError::Eof));
    assert!(leaves_out_of_step(&err));

    let mut held = state(Vec::new());
    assert!(!held.stale());
    held.out_of_step = true;
    assert!(held.stale());
}

/// A command a panic cut off leaves its stream marked out of step in the
/// session's read buffers, which io-free marks: the session is stale, and
/// the connection opened again starts with buffers built anew.
#[test]
fn a_command_a_panic_cut_off_opens_the_connection_again() {
    let mut held = state(Vec::new());
    held.buffers.mark_out_of_step(held.commands.handle);
    assert!(held.stale());

    let url = Url::parse(&held.url).unwrap();
    assert!(!held.reopened(&url).stale());
}

/// A relocation answers the UID its `COPYUID` states the message took in
/// the target (pimdir SYNC §4), so its create lands on it.
#[test]
fn a_relocation_answers_the_uid_its_copyuid_states() {
    let uid = |n: u32| NonZeroU32::new(n).unwrap();
    let code = ImapCopyUid {
        uid_validity: 7,
        source: vec![uid(1)..=uid(3), uid(7)..=uid(7)],
        destination: vec![uid(100)..=uid(101), uid(200)..=uid(201)],
    };

    assert_eq!(assigned(&code, "2"), Some("101".into()));
    assert_eq!(assigned(&code, "3"), Some("200".into()));
    assert_eq!(assigned(&code, "7"), Some("201".into()));
    assert_eq!(assigned(&code, "5"), None, "not copied");
    assert_eq!(assigned(&code, "x"), None);
}
