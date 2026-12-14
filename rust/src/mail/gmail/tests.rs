//! # Gmail tests
//!
//! The [`Gmail`] backend's own decisions over hand-built answers: how an
//! inner answer of a batch is taken, how a read walks its queue, how a
//! write converges and which label changes Gmail takes.

use std::{collections::HashMap, fs, time::Duration};

use io_gmail::v1::{
    batch::GmailBatchResponseError,
    rest::{
        messages::{GmailMessage, GmailMessageHeader, GmailMessagePayload},
        settings::send_as::GmailSendAs,
    },
    send::{GmailApiError, GmailSendError},
};
use io_http::coroutine::HttpSendError;
use serde_json::{Value, from_str, from_value, json};
use tempfile::tempdir;
use url::ParseError;

use crate::{
    error::{BridgeError, converged, coroutine_error},
    mail::gmail::*,
};

fn header(name: &str, value: &str) -> GmailMessageHeader {
    GmailMessageHeader {
        name: name.into(),
        value: value.into(),
    }
}

#[test]
fn a_relocation_into_the_trash_is_a_trash() {
    assert_eq!(relocation("INBOX", TRASH), GmailRelocation::Trash);
}

#[test]
fn a_relocation_out_of_the_trash_untrashes_first() {
    assert_eq!(
        relocation(TRASH, "Label_7"),
        GmailRelocation::Untrash {
            add: vec!["Label_7".into()]
        }
    );
}

#[test]
fn a_relocation_between_labels_swaps_them() {
    assert_eq!(
        relocation(INBOX, "Label_7"),
        GmailRelocation::Modify {
            add: vec!["Label_7".into()],
            remove: vec![INBOX.into()],
        }
    );
}

#[test]
fn a_metadata_read_becomes_a_decoded_envelope() {
    let message = GmailMessage {
        id: "m1".into(),
        label_ids: vec!["INBOX".into(), "UNREAD".into(), "STARRED".into()],
        // NOTE: the reception, a day after the `Date`: never the date.
        internal_date: Some("1700086400000".into()),
        payload: Some(GmailMessagePayload {
            headers: vec![
                header("Subject", "=?UTF-8?Q?Caf=C3=A9?="),
                header("From", "=?UTF-8?Q?Ren=C3=A9?= <rene@example.org>"),
                header("Date", "Tue, 14 Nov 2023 22:13:20 +0000"),
                header("Content-Type", "multipart/mixed; boundary=x"),
            ],
            ..Default::default()
        }),
        ..Default::default()
    };

    let envelope = envelope(message);

    assert_eq!(envelope.summary.subject, "Café");
    assert_eq!(envelope.summary.sender_name.as_deref(), Some("René"));
    assert_eq!(envelope.summary.sender.as_deref(), Some("rene@example.org"));
    assert_eq!(
        envelope.summary.date.as_deref(),
        Some("2023-11-14T22:13:20Z")
    );
    assert_eq!(envelope.summary.attachment, Some(true));
    assert!(!envelope.flags.iter().any(|flag| flag == "\\Seen"));
    assert!(envelope.flags.iter().any(|flag| flag == "\\Flagged"));
}

#[test]
fn trash_and_spam_take_a_message_out_of_its_other_labels() {
    let labels = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();

    let filed = labels(&["INBOX", "Label_7", "IMPORTANT"]);
    assert!(belongs(&filed, "INBOX"));
    assert!(belongs(&filed, "Label_7"));
    assert!(!belongs(&filed, "SENT"));

    let trashed = labels(&["TRASH", "Label_7"]);
    assert!(belongs(&trashed, "TRASH"));
    assert!(
        !belongs(&trashed, "Label_7"),
        "a trashed message is in the trash alone"
    );

    let junk = labels(&["SPAM", "INBOX"]);
    assert!(belongs(&junk, "SPAM"));
    assert!(!belongs(&junk, "INBOX"));
}

#[test]
fn a_history_names_each_move_once_and_reads_no_deleted_message() {
    let message = |id: &str| json!({ "message": { "id": id } });
    let labelled = |id: &str| json!({ "message": { "id": id }, "labelIds": ["INBOX"] });
    let records: Vec<GmailHistory> = from_value(json!([
        { "id": "1", "messagesAdded": [message("a"), message("b")] },
        { "id": "2", "labelsRemoved": [labelled("a")], "labelsAdded": [labelled("c")] },
        { "id": "3", "messagesDeleted": [message("b"), message("d")] },
    ]))
    .unwrap();

    let (changed, deleted) = history_changes(&records);
    assert_eq!(changed, ["a", "c"], "b was deleted after its arrival");
    assert_eq!(deleted, ["b", "d"]);
}

/// A metadata answer as Gmail writes it, for one message.
fn metadata(id: &str) -> GmailMessage {
    from_value(json!({
        "id": id,
        "threadId": "t1",
        "labelIds": ["INBOX", "Label_7", "UNREAD"],
        "sizeEstimate": 2048,
        "internalDate": "1700086400000",
        "payload": {
            "mimeType": "multipart/alternative",
            "headers": [
                {"name": "Date", "value": "Tue, 14 Nov 2023 22:13:20 +0100"},
                {"name": "Subject", "value": "=?UTF-8?Q?R=C3=A9union?="},
                {"name": "Message-ID", "value": "<m1@example.org>"}
            ]
        }
    }))
    .unwrap()
}

/// The source of one message.
fn source_of(id: &str) -> String {
    format!(
        "Date: Tue, 14 Nov 2023 22:13:20 +0100\r\nFrom: rene@example.org\r\nSubject: Mail {id}\r\nMessage-ID: <{id}@example.org>\r\n\r\nBody of {id}\r\n"
    )
}

/// A raw answer as Gmail writes it, for one message.
///
/// Its bytes in base64url, with its labels, size and reception beside.
fn raw(id: &str) -> GmailMessage {
    from_value(json!({
        "id": id,
        "threadId": "t1",
        "labelIds": ["INBOX", "Label_7", "STARRED"],
        "sizeEstimate": source_of(id).len(),
        "historyId": "991",
        "internalDate": "1700086400000",
        "raw": encode_raw(source_of(id).as_bytes()),
    }))
    .unwrap()
}

/// The minute quota refusal Gmail answered on 2026-10-07.
const MINUTE_QUOTA: &str = r#"{"error":{"code":403,"message":"Quota exceeded for quota metric 'Total Query Cost' and limit 'Units per minute per user'","errors":[{"message":"Quota exceeded","domain":"usageLimits","reason":"rateLimitExceeded"}],"status":"PERMISSION_DENIED"}}"#;

/// Gmail's per-user concurrency limit, as a batch's inner call meets it.
const CONCURRENCY: &str = r#"{"error":{"code":429,"message":"Too many concurrent requests for user","errors":[{"message":"Too many concurrent requests for user","domain":"global","reason":"rateLimitExceeded"}],"status":"RESOURCE_EXHAUSTED"}}"#;

/// Gmail's daily quota refusal.
const DAILY_QUOTA: &str = r#"{"error":{"code":403,"message":"Quota exceeded for quota metric 'Queries' and limit 'Queries per day'","errors":[{"message":"Daily Limit Exceeded","domain":"usageLimits","reason":"dailyLimitExceeded"}],"status":"PERMISSION_DENIED"}}"#;

/// An inner answer refusing a message read with `status` and `body`.
fn refused(status: u16, body: &str) -> GmailBatchResponseError {
    let mut api = GmailApiError::parse(status, body.as_bytes());
    api.method = "GET".into();
    GmailBatchResponseError::Api(api)
}

/// What one inner answer is taken as, by name.
fn kind(answer: Result<GmailMessage, GmailBatchResponseError>) -> String {
    match inner(answer) {
        Inner::Read(_) => "read".to_string(),
        Inner::Gone => "gone".into(),
        Inner::Busy => "busy".into(),
        Inner::Minute => "minute".into(),
        Inner::Daily => "daily".into(),
        Inner::Failed(err) => format!("failed {:?}", err.status),
    }
}

#[test]
fn an_inner_answer_is_read_gone_busy_minute_daily_or_failed() {
    assert_eq!(kind(Ok(metadata("a1"))), "read");
    assert_eq!(kind(Err(refused(404, r#"{"error":{"code":404}}"#))), "gone");
    assert_eq!(kind(Err(refused(429, CONCURRENCY))), "busy");
    assert_eq!(kind(Err(refused(403, MINUTE_QUOTA))), "minute");
    assert_eq!(
        kind(Err(GmailBatchResponseError::Missing)),
        "busy",
        "no part for the call at all"
    );
    assert_eq!(kind(Err(refused(403, DAILY_QUOTA))), "daily");
    assert_eq!(kind(Err(refused(401, "{}"))), "failed Some(401)");
    assert_eq!(kind(Err(refused(503, "{}"))), "busy");
}

#[test]
fn a_minute_refusal_waits_two_to_five_seconds_more_each_time() {
    let pauses: Vec<u64> = (1..=6).map(|count| minute_pause(count).as_secs()).collect();
    assert_eq!(pauses, [2, 3, 4, 5, 5, 5]);
}

fn ids(count: usize) -> Vec<String> {
    (0..count).map(|n| format!("m{n:03}")).collect()
}

/// The answers of one batch: each id read, but those `refusals` refuse
/// with their status and body.
fn answers(
    batch: &[String],
    refusals: &[(&str, u16, &str)],
) -> HashMap<String, Result<GmailMessage, GmailBatchResponseError>> {
    batch
        .iter()
        .map(|id| {
            let refusal = refusals.iter().find(|(refused, _, _)| refused == id);
            let answer = match refusal {
                Some((_, status, body)) => Err(refused(*status, body)),
                None => Ok(metadata(id)),
            };
            (id.clone(), answer)
        })
        .collect()
}

/// The ids a batch's answers hand on, gone ones as `None`.
fn handed(taken: Vec<Taken>) -> Vec<(String, bool)> {
    taken
        .into_iter()
        .map(|taken| match taken {
            Taken::Read(id, message) => (id, message.is_some()),
            Taken::Stop(err) => panic!("stopped: {}", err.message),
        })
        .collect()
}

/// The batch the queue asks next, metadata reads weighing nothing.
fn next_batch(queue: &mut ReadQueue) -> Vec<String> {
    match queue.next(|_| 0) {
        Next::Batch(batch) => batch,
        other => panic!("not a batch: {other:?}"),
    }
}

#[test]
fn reads_ride_batches_of_ten_the_refused_put_back_into_the_next() {
    let mut queue = ReadQueue::new(&ids(45));
    let busy = || Duration::from_millis(1_500);

    let first = next_batch(&mut queue);
    assert_eq!(first.len(), BATCH);
    let refusals = [("m007", 429, CONCURRENCY)];
    let read = handed(queue.answer(first, answers(&ids(10), &refusals), busy));
    assert_eq!(read.len(), 9, "the refused one is not handed");

    assert_eq!(queue.next(|_| 0), Next::Pause(Duration::from_millis(1_500)));
    let second = next_batch(&mut queue);
    assert_eq!(second[0], "m007", "at the head of the next batch");
    assert_eq!(second.len(), BATCH);
    let gone = [("m016", 404, "{}")];
    let all = answers(&second, &gone);
    let read = handed(queue.answer(second, all, busy));
    assert!(
        read.contains(&("m016".to_string(), false)),
        "gone, not failed"
    );
    assert!(read.contains(&("m007".to_string(), true)));

    let mut sizes = vec![BATCH, BATCH];
    while let Next::Batch(batch) = queue.next(|_| 0) {
        sizes.push(batch.len());
        let all = answers(&batch, &[]);
        queue.answer(batch, all, busy);
    }
    assert_eq!(sizes, [10, 10, 10, 10, 6], "the refused one rides again");
    assert_eq!(queue.next(|_| 0), Next::Done);
}

#[test]
fn minute_refusals_back_off_more_each_time_and_a_daily_one_stops() {
    let busy = || Duration::from_secs(1);
    let mut queue = ReadQueue::new(&ids(3));
    let mut paused = Vec::new();
    for _ in 0..2 {
        let batch = match queue.next(|_| 0) {
            Next::Batch(batch) => batch,
            Next::Pause(pause) => {
                paused.push(pause);
                next_batch(&mut queue)
            }
            other => panic!("{other:?}"),
        };
        let all = answers(&batch, &[("m001", 403, MINUTE_QUOTA)]);
        queue.answer(batch, all, busy);
    }
    if let Next::Pause(pause) = queue.next(|_| 0) {
        paused.push(pause);
    }
    assert_eq!(
        paused,
        [Duration::from_secs(2), Duration::from_secs(3)],
        "never the next wall-clock minute"
    );

    let mut queue = ReadQueue::new(&ids(3));
    let batch = next_batch(&mut queue);
    let all = answers(&batch, &[("m001", 403, DAILY_QUOTA)]);
    let taken = queue.answer(batch, all, busy);
    assert!(matches!(taken[0], Taken::Read(..)), "m000 read before it");
    match taken.last() {
        Some(Taken::Stop(err)) => assert_eq!(err.status, Some(403)),
        other => panic!("{other:?}"),
    }
    assert_eq!(taken.len(), 2, "nothing handed after it");
}

#[test]
fn a_message_refused_without_end_fails_the_read() {
    let busy = || Duration::from_secs(1);
    let mut queue = ReadQueue::new(&ids(1));
    let mut batches = 0;
    loop {
        let batch = match queue.next(|_| 0) {
            Next::Pause(_) => continue,
            Next::Batch(batch) => batch,
            other => panic!("{other:?}"),
        };
        batches += 1;
        let all = answers(&batch, &[("m000", 429, CONCURRENCY)]);
        if let Some(Taken::Stop(_)) = queue.answer(batch, all, busy).pop() {
            break;
        }
    }
    assert_eq!(batches, 6, "MAX_TRIES batches, then the read fails");
}

#[test]
fn raw_batches_hold_about_eight_megabytes_and_a_large_message_goes_alone() {
    const MB: u64 = 1024 * 1024;
    let sizes: HashMap<&str, u64> = [
        ("m000", MB),
        ("m001", 3 * MB),
        ("m002", 6 * MB),
        ("m003", 4 * MB),
        ("m004", 2 * MB),
        ("m005", MB),
    ]
    .into();
    let size = |id: &str| sizes[id];
    let mut queue = ReadQueue::new(&ids(6));

    let strings = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
    assert_eq!(
        queue.next(size),
        Next::Batch(strings(&["m000", "m001"])),
        "4 MB, short of the next one past ALONE_BYTES"
    );
    assert_eq!(queue.next(size), Next::Alone("m002".into()));
    assert_eq!(
        queue.next(size),
        Next::Batch(strings(&["m003", "m004", "m005"])),
        "7 MB"
    );
    assert_eq!(queue.next(size), Next::Done);
}

#[test]
fn a_raw_read_writes_the_bytes_with_their_labels_and_reception() {
    let dir = tempdir().unwrap();

    let message = written("18b0/a1".into(), raw("18b0/a1"), dir.path()).unwrap();

    assert_eq!(message.path, dir.path().join("18b0_a1.eml"));
    let bytes = fs::read(&message.path).unwrap();
    assert_eq!(bytes, source_of("18b0/a1").as_bytes());
    assert_eq!(message.size, bytes.len());
    assert_eq!(message.labels, ["INBOX", "Label_7", "STARRED"]);
    assert_eq!(message.received, Some(1_700_086_400_000));
    assert!(message.flags.iter().any(|flag| flag == "\\Seen"));
    assert!(message.flags.iter().any(|flag| flag == "\\Flagged"));
    assert_eq!(message.summary.subject, "Mail 18b0/a1");
    assert_eq!(
        message.summary.date.as_deref(),
        Some("2023-11-14T21:13:20Z"),
        "the Date header, never the reception"
    );
}

/// A write answered `status` and `body`, as [`Gmail::run`] hands it on.
fn write_answered(status: u16, body: &str) -> Result<Option<()>, BridgeError> {
    let api = GmailApiError::parse(status, body.as_bytes());
    let failed: Result<(), GmailSendError> = Err(GmailSendError::Api(Box::new(api)));
    converged(failed.map_err(|err| coroutine_error(&err)))
}

#[test]
fn a_write_on_a_message_gone_converges() {
    let gone = r#"{"error":{"code":404,"message":"Requested entity was not found.","status":"NOT_FOUND"}}"#;

    // NOTE: a message deleted for good, purged, or a draft saved under a
    // new id since the listing: nothing is left to write.
    assert_eq!(write_answered(404, gone).unwrap(), None);

    // NOTE: the 404 crosses as one, for a copy of nothing to be refused.
    let api = GmailApiError::parse(404, gone.as_bytes());
    let refused = coroutine_error(&GmailSendError::Api(Box::new(api)));
    assert_eq!(refused.status, Some(404));
}

#[test]
fn a_write_failing_otherwise_still_fails() {
    let failed = write_answered(503, "{}").unwrap_err();
    assert_eq!(failed.status, Some(503));

    let written = converged(Ok::<_, BridgeError>(vec!["INBOX", "STARRED"]));
    assert_eq!(written.unwrap(), Some(vec!["INBOX", "STARRED"]));
}

/// Gmail takes no label change naming `SENT` or `DRAFT`: a move into or out
/// of either, other than into the trash, and a copy into either, are
/// refused before any request, saying why.
#[test]
fn a_move_or_copy_naming_sent_or_drafts_is_refused_unsent() {
    let moves = [
        ("SENT", "Label_7"),
        ("DRAFT", INBOX),
        (INBOX, "SENT"),
        (TRASH, "DRAFT"),
    ];
    for (from, to) in moves {
        let fixed = match relocation(from, to) {
            GmailRelocation::Refused { label } => label,
            other => panic!("{from} to {to}: {other:?}"),
        };
        assert!(FIXED_LABELS.contains(&fixed.as_str()), "{from} to {to}");
    }

    let err = copy_refusal("SENT").expect("a copy into SENT");
    assert!(err.refused, "{}", err.message);
    assert!(err.message.contains("Gmail"), "{}", err.message);
    assert!(copy_refusal("Label_7").is_none());
}

/// A removal from `SENT` or `DRAFT`, and a move out of either into the
/// trash, go to the trash, the one way out Gmail takes.
#[test]
fn a_removal_from_sent_or_drafts_is_a_trash() {
    for from in ["SENT", "DRAFT"] {
        assert_eq!(detachment(from), GmailDetachment::Trash, "{from}");
        assert_eq!(relocation(from, TRASH), GmailRelocation::Trash, "{from}");
    }
    assert_eq!(detachment(TRASH), GmailDetachment::Untrash);
    assert_eq!(detachment("Label_7"), GmailDetachment::Modify);
}

/// A send-as alias still pending verification is no address the user may
/// send from; an accepted one, or one needing none, is.
#[test]
fn a_pending_send_as_alias_is_dropped() {
    let aliases: Vec<GmailSendAs> = from_value(json!([
        {"sendAsEmail": "a@x.org"},
        {"sendAsEmail": "b@x.org", "verificationStatus": "accepted"},
        {"sendAsEmail": "c@x.org", "verificationStatus": "pending"},
    ]))
    .unwrap();

    assert_eq!(send_as_addresses(aliases), ["a@x.org", "b@x.org"]);
}

/// A send refused before any byte went out (an argument the coroutine
/// refuses, a URL or a body that would not build) or answered by a status
/// is not taken; a failure of the exchange may have sent it.
#[test]
fn a_send_refused_inside_the_coroutine_is_not_taken() {
    let refused = GmailSendError::InvalidRequest("no user".into());
    assert!(!send_taken(&refused));
    let unbuilt = GmailSendError::ParseUrl(ParseError::EmptyHost);
    assert!(!send_taken(&unbuilt));

    let lost = GmailSendError::Send(HttpSendError::UrlUnsupportedScheme("ftp".into()));
    assert!(send_taken(&lost));

    let unparsed = from_str::<Value>("<html>accepted</html>").unwrap_err();
    let unparsed = GmailSendError::ParseResponse(unparsed);
    assert!(send_taken(&unparsed), "a 200 is a send that went");
}

/// The account's listing leaves spam and trash out and names no label; a
/// label view lists its label, with spam and trash where the label is one
/// of them or a marker.
#[test]
fn spam_and_trash_are_never_stepped_and_a_label_view_steps_its_label() {
    let account = list_filter(None, None);
    assert_eq!(account.label_ids, Vec::<String>::new());
    assert!(!account.spam_and_trash);
    assert_eq!(account.query, None);

    let label = list_filter(Some("Label_1"), Some(1_700_000_000));
    assert_eq!(label.label_ids, ["Label_1"]);
    assert!(!label.spam_and_trash);
    assert_eq!(label.query.as_deref(), Some("after:1700000000"));

    for view in [TRASH, SPAM, UNREAD, STARRED] {
        assert!(list_filter(Some(view), None).spam_and_trash, "{view}");
    }
}
