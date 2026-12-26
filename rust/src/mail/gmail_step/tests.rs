//! # Gmail step tests
//!
//! The step's own decisions over hand-built pages and histories: which ids
//! a step takes, how a history projects on a label, how a round names its
//! ids by their markers, and how a run shares what it read.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Barrier,
        atomic::{AtomicUsize, Ordering},
    },
    thread,
};

use io_pimdir::summary::mail::PimdirMailSummary;

use crate::mail::{
    gmail::{GmailEnvelope, GmailHistoryDelta, GmailIds, INBOX, STARRED, TRASH, UNREAD},
    gmail_step::{GmailRun, Marks, project, round_page, round_since, take_fresh},
    listing::{Listing, MailRequest, Scope},
};

const CLIENTS: &str = "Label_1";

fn id(index: usize) -> String {
    format!("m{index:04}")
}

fn ids(range: impl Iterator<Item = usize>) -> Vec<String> {
    range.map(id).collect()
}

/// One message's envelope under `labels`, dated `date`.
fn envelope(labels: &[&str], date: &str) -> GmailEnvelope {
    GmailEnvelope {
        labels: labels.iter().map(|label| label.to_string()).collect(),
        flags: vec!["\\Seen".into()],
        summary: PimdirMailSummary {
            date: Some(date.into()),
            ..Default::default()
        },
    }
}

#[test]
fn a_first_step_reads_fifty_once_and_lands_them_in_every_label() {
    let mut fresh = Vec::new();
    let held = HashSet::new();

    let full = take_fresh(&mut fresh, ids(0..500), &held, 50);

    assert!(full, "a step's worth from the first page");
    assert_eq!(fresh, ids(0..50));
    assert!(!take_fresh(&mut fresh, ids(0..10), &held, 60));
    assert_eq!(fresh, ids(0..50), "an id taken is never taken twice");
}

/// The first fifty held by a step, the 60th from a search: a step takes
/// the rest, whatever their dates.
#[test]
fn a_step_takes_the_ids_not_held_whatever_their_dates() {
    let held: HashSet<String> = ids(0..50).into_iter().chain([id(60)]).collect();
    let mut fresh = Vec::new();

    assert!(!take_fresh(&mut fresh, ids(0..80), &held, 50));
    assert!(take_fresh(&mut fresh, ids(80..150), &held, 50));

    let expected: Vec<String> = (50..=100).filter(|index| *index != 60).map(id).collect();
    assert_eq!(fresh, expected);
}

#[test]
fn the_last_step_says_the_account_is_exhausted() {
    let held: HashSet<String> = ids(0..50).into_iter().collect();
    let mut fresh = Vec::new();

    let full = take_fresh(&mut fresh, ids(0..70), &held, 50);

    assert!(!full, "the listing ran out short of a step");
    assert_eq!(fresh.len(), 20);
}

#[test]
fn archiving_and_labelling_move_placements() {
    let history = GmailHistoryDelta {
        changed: vec![id(1), id(2), id(4)],
        deleted: Vec::new(),
        next: "2".into(),
    };
    let date = "2026-11-01T00:00:00Z";
    let read: HashMap<String, Option<GmailEnvelope>> = [
        (id(1), Some(envelope(&[], date))),
        (id(2), Some(envelope(&[INBOX, CLIENTS], date))),
        (id(4), Some(envelope(&[CLIENTS], date))),
    ]
    .into();

    let inbox = project(&history, &read, INBOX, &Scope::default());
    let members: Vec<&str> = inbox
        .items
        .iter()
        .map(|item| item.handle.as_str())
        .collect();
    assert_eq!(members, ["m0002"], "labelled, still in the inbox");
    assert_eq!(inbox.vanished, [id(1), id(4)], "archived, moved");
    assert_eq!(inbox.checkpoint.as_deref(), Some("2"));

    let clients = project(&history, &read, CLIENTS, &Scope::default());
    let members: Vec<&str> = clients
        .items
        .iter()
        .map(|item| item.handle.as_str())
        .collect();
    assert_eq!(members, ["m0002", "m0004"]);
}

#[test]
fn a_trashed_mail_leaves_its_labels_and_a_deleted_one_goes_unread() {
    let history = GmailHistoryDelta {
        changed: vec![id(1)],
        deleted: vec![id(2)],
        next: "3".into(),
    };
    let read: HashMap<String, Option<GmailEnvelope>> = [(
        id(1),
        Some(envelope(&[TRASH, INBOX, CLIENTS], "2026-11-01T00:00:00Z")),
    )]
    .into();

    for label in [INBOX, CLIENTS] {
        let page = project(&history, &read, label, &Scope::default());
        assert!(page.items.is_empty(), "{label}");
        assert_eq!(page.vanished, [id(1), id(2)], "{label}");
    }
    let trash = project(&history, &read, TRASH, &Scope::default());
    let members: Vec<&str> = trash
        .items
        .iter()
        .map(|item| item.handle.as_str())
        .collect();
    assert_eq!(members, ["m0001"], "in the trash alone");
    assert_eq!(trash.vanished, [id(2)], "deleted, and never read");
}

#[test]
fn an_expired_history_lists_a_labels_ids_by_their_markers_alone() {
    let request = MailRequest {
        listing: Listing::Round {
            cursor: None,
            band: false,
        },
        scope: Scope::default(),
        covered: true,
        received: Some(1_700_000_000_500),
    };
    assert_eq!(
        round_since(&request),
        Some(1_699_999_999),
        "from the oldest reception held, a second earlier"
    );
    let unbounded = MailRequest {
        received: None,
        ..request
    };
    assert_eq!(round_since(&unbounded), None);

    let marks = Marks {
        unread: [id(3)].into(),
        starred: [id(4)].into(),
    };
    let page = GmailIds {
        ids: ids(3..6),
        next: Some("t2".into()),
    };
    let first = round_page(page, &marks, None, "1".into());

    let marked: Vec<(&str, Vec<String>)> = first
        .items
        .iter()
        .map(|item| (item.handle.as_str(), item.flags.clone()))
        .collect();
    assert_eq!(
        marked,
        [
            ("m0003", Vec::new()),
            ("m0004", vec!["\\Seen".to_string(), "\\Flagged".to_string()]),
            ("m0005", vec!["\\Seen".to_string()]),
        ]
    );
    assert!(first.items.iter().all(|item| item.summary.is_none()));
    assert_eq!(first.checkpoint.as_deref(), Some("1"));
    assert_eq!(first.cursor.as_deref(), Some("l:t2"));

    let page = GmailIds {
        ids: ids(6..7),
        next: None,
    };
    let last = round_page(page, &marks, Some("l:t2"), "1".into());
    assert_eq!(last.checkpoint, None, "the first page carries it");
    assert_eq!(last.cursor, None);
}

/// A history from `start` changing `changed`.
fn history(changed: Vec<String>) -> Option<GmailHistoryDelta> {
    Some(GmailHistoryDelta {
        changed,
        deleted: Vec::new(),
        next: "9".into(),
    })
}

#[test]
fn two_threads_on_one_run_read_each_moved_mail_once() {
    for _ in 0..8 {
        let run = Arc::new(GmailRun::default());
        let histories = Arc::new(AtomicUsize::new(0));
        let reads = Arc::new(AtomicUsize::new(0));
        let barrier = Arc::new(Barrier::new(4));
        let moved = ids(0..40);

        let workers: Vec<_> = (0..4)
            .map(|_| {
                let run = Arc::clone(&run);
                let histories = Arc::clone(&histories);
                let reads = Arc::clone(&reads);
                let barrier = Arc::clone(&barrier);
                let moved = moved.clone();
                thread::spawn(move || {
                    barrier.wait();
                    let (history, at) = run
                        .history("1", || {
                            histories.fetch_add(1, Ordering::SeqCst);
                            Ok(history(moved))
                        })
                        .unwrap()
                        .unwrap();
                    run.envelopes(&history.changed, at, |batch| {
                        reads.fetch_add(batch.len(), Ordering::SeqCst);
                        Ok(batch
                            .iter()
                            .map(|id| (id.clone(), Some(envelope(&[CLIENTS], ""))))
                            .collect())
                    })
                    .unwrap()
                    .len()
                })
            })
            .collect();
        let read: Vec<usize> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();

        assert_eq!(read, [40, 40, 40, 40], "every worker sees every one");
        assert_eq!(histories.load(Ordering::SeqCst), 1);
        assert_eq!(reads.load(Ordering::SeqCst), 40, "each read once");
    }
}

/// A move a pass pushes lands in its target listed after it in that pass:
/// the run replays the history again and reads the moved message again.
#[test]
fn a_move_pushed_in_a_pass_lands_in_the_target_listed_after_it() {
    let run = GmailRun::default();
    let mut histories = 0;
    let mut reads = Vec::new();
    let mut list = |run: &GmailRun, labels: &[&str]| {
        let (history, at) = run
            .history("1", || {
                histories += 1;
                Ok(history(vec![id(0)]))
            })
            .unwrap()
            .unwrap();
        run.envelopes(&history.changed, at, |batch| {
            reads.extend(batch.iter().cloned());
            Ok(batch
                .iter()
                .map(|id| (id.clone(), Some(envelope(labels, ""))))
                .collect())
        })
        .unwrap()
    };

    let inbox = list(&run, &[INBOX]);
    assert!(inbox[&id(0)].as_ref().unwrap().belongs(INBOX));
    run.refiled(&id(0));
    let trash = list(&run, &[TRASH]);

    assert!(trash[&id(0)].as_ref().unwrap().belongs(TRASH));
    assert_eq!(histories, 2, "replayed again after the move");
    assert_eq!(reads, [id(0), id(0)], "read again for the replay");
}

#[test]
fn an_envelope_held_by_the_run_is_not_read_again() {
    let run = GmailRun::default();
    let reads = AtomicUsize::new(0);
    let read = |run: &GmailRun| {
        run.envelopes(&[id(0)], 0, |batch| {
            reads.fetch_add(batch.len(), Ordering::SeqCst);
            Ok(batch
                .iter()
                .map(|id| (id.clone(), Some(envelope(&[UNREAD, STARRED], ""))))
                .collect())
        })
        .unwrap()
    };

    read(&run);
    read(&run);
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    run.forget(&id(0));
    read(&run);
    assert_eq!(
        reads.load(Ordering::SeqCst),
        2,
        "forgotten after the app changed it"
    );
}
