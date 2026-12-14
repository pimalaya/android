//! # JMAP read tests
//!
//! Blob reads over hand-built gets and downloads; a run's changes shared.

use std::{
    collections::BTreeMap,
    fs,
    ops::Range,
    sync::atomic::{AtomicUsize, Ordering},
};

use jiff::{SignedDuration, Timestamp};
use serde_json::{from_value, json};
use tempfile::TempDir;

use crate::{error::BridgeError, mail::jmap_step::*};

/// The `n`th newest message's date, an hour apart, received a minute
/// after it was written.
fn dates(n: usize) -> (String, String) {
    let base: Timestamp = "2026-10-10T12:00:00Z".parse().unwrap();
    let sent = base - SignedDuration::from_hours(n as i64);
    let received = sent + SignedDuration::from_mins(1);
    let format = |at: Timestamp| at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    (format(sent), format(received))
}

fn email(n: usize, mailboxes: &[&str]) -> JmapEmail {
    let (sent, received) = dates(n);
    let mailbox_ids: BTreeMap<&str, bool> = mailboxes.iter().map(|id| (*id, true)).collect();
    from_value(json!({
        "id": format!("e{n:03}"),
        "blobId": format!("b{n:03}"),
        "mailboxIds": mailbox_ids,
        "keywords": {"$seen": true},
        "subject": format!("Message {n}"),
        "from": [{"email": "a@example.org"}],
        "sentAt": sent,
        "receivedAt": received,
        "size": 100,
    }))
    .unwrap()
}

fn ids(range: Range<usize>) -> Vec<String> {
    range.map(|n| format!("e{n:03}")).collect()
}

/// What a read asked: its `Email/get` chunks and its downloads.
#[derive(Default)]
struct Asked {
    gets: Vec<Vec<String>>,
    downloads: Vec<String>,
}

/// Reads `asked` over an account of `size` emails, `chunk` ids a get, the
/// downloads of `failing` blobs failing with their status.
fn read(
    size: usize,
    asked: &[String],
    chunk: usize,
    failing: &[(&str, u16)],
    dir: &TempDir,
) -> (Result<Sources, BridgeError>, Asked) {
    let emails: Vec<JmapEmail> = (0..size).map(|n| email(n, &["inbox"])).collect();
    let mut calls = Asked::default();
    let read = read_sources(
        &mut calls,
        asked,
        chunk,
        dir.path(),
        |calls, ids| {
            calls.gets.push(ids.clone());
            Ok(emails
                .iter()
                .filter(|email| ids.contains(email.id.as_ref().unwrap()))
                .cloned()
                .collect())
        },
        |calls, blob| {
            calls.downloads.push(blob.to_string());
            match failing.iter().find(|(failed, _)| *failed == blob) {
                Some((_, status)) => Err(BridgeError {
                    message: "refused".into(),
                    status: Some(*status),
                    ..Default::default()
                }),
                None => Ok(format!("Subject: {blob}\r\n\r\nBody\r\n").into_bytes()),
            }
        },
    );
    (read, calls)
}

#[test]
fn blobs_are_named_in_one_get_then_downloaded_one_by_one() {
    let dir = TempDir::new().unwrap();
    let mut asked = ids(0..10);
    asked.push("gone".into());

    let (read, calls) = read(20, &asked, 50, &[("b004", 500)], &dir);
    let read = read.unwrap();

    assert_eq!(calls.gets.len(), 1);
    assert_eq!(calls.downloads.len(), 10);
    assert_eq!(read.gone, ["gone"], "gone, not failed");
    let fetched: Vec<&str> = read
        .fetched
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(fetched.len(), 9);
    assert!(!fetched.contains(&"e004"), "a failed download is left out");
    let written = fs::read(&read.fetched[0].path).unwrap();
    assert_eq!(written, b"Subject: b000\r\n\r\nBody\r\n");
}

#[test]
fn blobs_are_named_a_chunk_at_a_time() {
    let dir = TempDir::new().unwrap();

    let (read, calls) = read(20, &ids(0..10), 4, &[], &dir);

    assert_eq!(read.unwrap().fetched.len(), 10);
    let chunks: Vec<usize> = calls.gets.iter().map(Vec::len).collect();
    assert_eq!(chunks, [4, 4, 2]);
}

#[test]
fn an_expired_token_fails_the_sources() {
    let dir = TempDir::new().unwrap();

    let (read, calls) = read(5, &ids(0..5), 50, &[("b001", 401)], &dir);

    assert_eq!(read.unwrap_err().status, Some(401));
    assert_eq!(calls.downloads, ["b000", "b001"], "nothing after it");
}

#[test]
fn only_an_expired_token_fails_a_download_for_the_read() {
    let failed = |status| BridgeError {
        status: Some(status),
        ..Default::default()
    };
    assert_eq!(download_failure(&failed(401)), Download::Fail);
    for status in [403, 404, 500, 503] {
        assert_eq!(
            download_failure(&failed(status)),
            Download::Skip,
            "{status}"
        );
    }
    assert_eq!(
        gone_ids(&ids(0..3), &[email(1, &["inbox"])]),
        ["e000", "e002"]
    );
}

#[test]
fn a_run_reads_the_changes_from_one_state_once() {
    let run = JmapRun::default();
    let reads = AtomicUsize::new(0);
    let read = || {
        reads.fetch_add(1, Ordering::SeqCst);
        Ok(Some(JmapDelta {
            next: "s2".into(),
            emails: vec![email(0, &["inbox"])],
            gone: vec!["e009".into()],
        }))
    };

    let first = run.delta("s1", read).unwrap().unwrap();
    let second = run.delta("s1", read).unwrap().unwrap();
    run.delta("s0", read).unwrap();

    assert_eq!(reads.load(Ordering::SeqCst), 2);
    assert!(Arc::ptr_eq(&first, &second));
}

/// A move the run pushed is replayed by a mailbox listed after it, so its
/// target lands it in the same pass, as `GmailRun::refiled` has it.
#[test]
fn a_move_the_run_pushed_reads_the_changes_again() {
    let run = JmapRun::default();
    let reads = AtomicUsize::new(0);
    let read = || {
        reads.fetch_add(1, Ordering::SeqCst);
        Ok(Some(JmapDelta {
            next: "s2".into(),
            emails: vec![email(0, &["trash"])],
            gone: Vec::new(),
        }))
    };

    run.delta("s1", read).unwrap();
    run.delta("s1", read).unwrap();
    run.refiled();
    run.delta("s1", read).unwrap();

    assert_eq!(
        reads.load(Ordering::SeqCst),
        2,
        "read again after the move alone"
    );
}

#[test]
fn a_run_keeps_no_failure_and_remembers_an_expired_state() {
    let run = JmapRun::default();

    let failed = run.delta("s1", || Err("down".into()));
    assert!(failed.is_err());
    let read = run.delta("s1", || Ok(None)).unwrap();
    assert!(read.is_none());
    let kept = run
        .delta("s1", || panic!("an expired state is not read again"))
        .unwrap();
    assert!(kept.is_none());
}

#[test]
fn the_sessions_of_one_run_share_it() {
    let one = join("jmap://example.org\u{0}me", 7);
    let other = join("jmap://example.org\u{0}me", 7);
    let alone = join("jmap://example.org\u{0}me", 0);

    assert!(Arc::ptr_eq(&one, &other));
    assert!(!Arc::ptr_eq(&one, &alone));
}
