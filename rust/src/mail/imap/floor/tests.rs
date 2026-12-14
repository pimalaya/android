//! The floor walk driven by hand: each step answered from a mailbox of
//! dated messages held in the test, every step asked recorded.

use core::cmp::Reverse;
use std::pin::pin;

use io_free::{
    buffer::ReadBufferNone,
    io::Io,
    pump::{Pump, PumpState},
};
use jiff::{SignedDuration, Timestamp};

use crate::{
    error::BridgeError,
    mail::{
        imap::floor::{Dated, FloorAsk, FloorRead, FloorStep, imap_floor},
        listing::{Floor, Scope},
    },
};

/// The instant the walks run at.
const NOW: &str = "2026-10-01T00:00:00Z";

/// One message of the mailbox.
struct Message {
    uid: u32,
    /// Its `Date` header, RFC 3339.
    date: String,
    /// Its `INTERNALDATE`, RFC 3339.
    received: String,
}

/// A mailbox answering a walk's steps, and what the walk asked of it.
struct Mailbox {
    messages: Vec<Message>,
    asked: Vec<FloorAsk>,
    /// Every UID whose date was asked, in order.
    dated: Vec<u32>,
}

impl Mailbox {
    fn new(messages: Vec<Message>) -> Self {
        Self {
            messages,
            asked: Vec::new(),
            dated: Vec::new(),
        }
    }

    /// The UIDs dated in `[since, until)`, newest UID first.
    fn scoped(&self, scope: &Scope) -> Vec<u32> {
        let at = |instant: &Option<String>| {
            instant
                .as_deref()
                .map(|instant| instant.parse::<Timestamp>().unwrap())
        };
        let (since, until) = (at(&scope.since), at(&scope.until));
        let mut uids: Vec<u32> = self
            .messages
            .iter()
            .filter(|message| {
                let date: Timestamp = message.date.parse().unwrap();
                since.is_none_or(|since| date >= since) && until.is_none_or(|until| date < until)
            })
            .map(|message| message.uid)
            .collect();
        uids.sort_unstable_by(|a, b| b.cmp(a));
        uids
    }

    /// The UIDs dated below `ceiling` within `window` days, newest `Date`
    /// first.
    fn sorted(&self, ceiling: Option<&str>, window: Option<i64>) -> Vec<u32> {
        let top: Timestamp = ceiling.unwrap_or(NOW).parse().unwrap();
        let since = window.map(|days| {
            top.checked_sub(SignedDuration::from_hours(24 * days))
                .unwrap()
                .to_string()
        });
        let until = ceiling.map(String::from);
        let mut uids = self.scoped(&Scope { since, until });
        uids.sort_by_key(|uid| {
            let message = self.messages.iter().find(|m| m.uid == *uid).unwrap();
            Reverse(message.date.parse::<Timestamp>().unwrap())
        });
        uids
    }

    fn answer(&mut self, ask: &FloorAsk) -> FloorRead {
        match ask {
            FloorAsk::Sorted { ceiling, window } => {
                FloorRead::Uids(Ok(self.sorted(ceiling.as_deref(), *window)))
            }
            FloorAsk::Scoped(scope) | FloorAsk::Searched(scope) => {
                FloorRead::Uids(Ok(self.scoped(scope)))
            }
            FloorAsk::Dates(uids) => {
                let mut dates = Vec::new();
                for uid in uids {
                    if let Some(message) = self.messages.iter().find(|m| m.uid == *uid) {
                        self.dated.push(*uid);
                        dates.push(Dated {
                            date: Some(message.date.clone()),
                            received: Some(message.received.parse().unwrap()),
                        });
                    }
                }
                FloorRead::Dates(Ok(dates))
            }
        }
    }

    /// Walks `floor` over the mailbox, each step answered in turn.
    fn walk(&mut self, sorts: bool, floor: &mut Floor) -> Result<(), BridgeError> {
        let now = NOW.parse().unwrap();
        let walk = pin!(imap_floor(Io::new(), "INBOX", sorts, floor, now));
        let mut pump = Pump::<FloorStep, _, _>::new(walk, ReadBufferNone::default());
        loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => {
                    let read = self.answer(&request);
                    self.asked.push(request);
                    answer.reply(read);
                }
                PumpState::Complete(done) => return done,
            }
        }
    }

    /// How many steps of a kind the walk asked.
    fn asked(&self, kind: fn(&FloorAsk) -> bool) -> usize {
        self.asked.iter().filter(|ask| kind(ask)).count()
    }

    /// The size of every dates step, in order.
    fn parts(&self) -> Vec<usize> {
        self.asked
            .iter()
            .filter_map(|ask| match ask {
                FloorAsk::Dates(uids) => Some(uids.len()),
                _ => None,
            })
            .collect()
    }
}

fn sorted(ask: &FloorAsk) -> bool {
    matches!(ask, FloorAsk::Sorted { .. })
}

fn searched(ask: &FloorAsk) -> bool {
    matches!(ask, FloorAsk::Searched(_))
}

/// The instant `days` days and `hours` hours before 1 October 2026.
fn back(days: i64, hours: i64) -> String {
    let top: Timestamp = NOW.parse().unwrap();
    top.checked_sub(SignedDuration::from_hours(24 * days + hours))
        .unwrap()
        .to_string()
}

/// `count` messages, UID `count` the newest, one a day back from the top,
/// each received when it was sent.
fn daily(count: u32) -> Vec<Message> {
    (1..=count)
        .map(|uid| {
            let date = back(i64::from(count - uid), 12);
            Message {
                uid,
                received: date.clone(),
                date,
            }
        })
        .collect()
}

/// `imports` messages above `daily(count)`'s UIDs, as an import leaves
/// them: dated 2025 in no order, received when dated.
fn imported(count: u32, imports: u32) -> Vec<Message> {
    let mut messages = daily(count);
    for index in 0..imports {
        let date = format!(
            "2025-{:02}-{:02}T08:00:00Z",
            1 + (index * 7) % 12,
            1 + (index * 13) % 28
        );
        messages.push(Message {
            uid: count + 1 + index,
            received: date.clone(),
            date,
        });
    }
    messages
}

/// `imports` messages above `daily(count)`'s UIDs, appended in date order:
/// one a day from 1 January 2025, received when dated.
fn appended(count: u32, imports: u32) -> Vec<Message> {
    let first: Timestamp = "2025-01-01T08:00:00Z".parse().unwrap();
    let mut messages = daily(count);
    for index in 0..imports {
        let date = first
            .checked_add(SignedDuration::from_hours(24 * i64::from(index)))
            .unwrap()
            .to_string();
        messages.push(Message {
            uid: count + 1 + index,
            received: date.clone(),
            date,
        });
    }
    messages
}

/// The newest UID is an import dated years back: by UID it would be among
/// the 50 newest and drag their floor to 2019; by date it is not.
#[test]
fn a_sorted_floor_is_the_fiftieth_by_date_whatever_the_uids() {
    let mut messages = daily(120);
    messages.push(Message {
        uid: 121,
        date: String::from("2019-03-01T10:00:00Z"),
        received: back(0, 1),
    });
    let mut mailbox = Mailbox::new(messages);

    let mut floor = Floor::new(Some(NOW), 50);
    mailbox.walk(true, &mut floor).unwrap();

    assert_eq!(floor.reply().floor, Some(back(49, 12)));
    assert_eq!(
        mailbox.asked[0],
        FloorAsk::Sorted {
            ceiling: Some(NOW.into()),
            window: Some(90),
        },
        "90 days below the ceiling first"
    );
    assert_eq!(mailbox.asked(sorted), 1);
    assert_eq!(mailbox.dated.len(), 50, "the 50 newest by date alone");
    assert!(!mailbox.dated.contains(&121));
}

/// One message every three days: 30 within 90 days, the 20 more a chunk
/// needs within a year. The first window's headers are asked again, which
/// the session's cache answers ([`known_headers`]).
///
/// [`known_headers`]: crate::mail::imap::known_headers
#[test]
fn a_sorted_floor_widens_its_window_until_it_is_full() {
    let messages: Vec<Message> = (1..=200)
        .map(|uid| {
            let date = back(3 * i64::from(200 - uid), 12);
            Message {
                uid,
                received: date.clone(),
                date,
            }
        })
        .collect();
    let mut mailbox = Mailbox::new(messages);

    let mut floor = Floor::new(Some(NOW), 50);
    mailbox.walk(true, &mut floor).unwrap();

    assert_eq!(floor.reply().floor, Some(back(3 * 49, 12)));
    let windows: Vec<Option<i64>> = mailbox
        .asked
        .iter()
        .filter_map(|ask| match ask {
            FloorAsk::Sorted { window, .. } => Some(*window),
            _ => None,
        })
        .collect();
    assert_eq!(windows, [Some(90), Some(365)], "90 days, then a year");
    assert_eq!(mailbox.parts(), [30, 50]);
}

/// A mailbox holding fewer than a chunk below the ceiling is read whole,
/// every window widened, and leaves no floor.
#[test]
fn a_sorted_floor_short_of_its_count_everywhere_takes_what_it_found() {
    let mut mailbox = Mailbox::new(daily(10));

    let mut floor = Floor::new(Some(NOW), 50);
    mailbox.walk(true, &mut floor).unwrap();

    assert_eq!(mailbox.asked(sorted), 3, "90 days, a year, then all");
    let reply = floor.reply();
    assert_eq!(reply.floor, None, "whole below the ceiling");
    assert_eq!(reply.dated, 10);
}

/// Among the newest UIDs, a message dated 2019 that arrived with its
/// neighbours is no longer among the 50 newest by date.
#[test]
fn without_sort_the_floor_is_the_fiftieth_by_date_among_the_newest_uids() {
    let mut messages = daily(60);
    messages[54].date = String::from("2019-03-01T10:00:00Z");
    let mut mailbox = Mailbox::new(messages);

    let mut floor = Floor::new(None, 50);
    mailbox.walk(false, &mut floor).unwrap();

    let reply = floor.reply();
    assert_eq!(reply.dated, 50);
    assert_eq!(
        reply.floor,
        Some(back(50, 12)),
        "UID 10's, the 50th by date"
    );
    assert_eq!(mailbox.asked(sorted), 0);
    assert_eq!(mailbox.asked[0], FloorAsk::Scoped(Scope::default()));
}

/// Gmail IMAP after an import: the 300 newest UIDs are mail of 2025 whose
/// INTERNALDATE is its Date, the 100 below them this autumn's. Their 50
/// newest by UID would floor the inbox in 2025: the sample doubles.
#[test]
fn without_sort_imported_mail_among_the_newest_uids_widens_the_sample() {
    let mut mailbox = Mailbox::new(imported(100, 300));

    let mut floor = Floor::new(None, 50);
    mailbox.walk(false, &mut floor).unwrap();

    let reply = floor.reply();
    assert_eq!(reply.floor, Some(back(49, 12)), "this autumn's 50th");
    assert_eq!(reply.dates.first(), Some(&back(0, 12)));
    assert_eq!(mailbox.parts(), [50, 50, 100, 200], "the sample doubled");
}

/// Imports appended in date order: the sample's second part is older
/// than its first, so it settles, and the days below it are bisected.
#[test]
fn without_sort_imports_appended_in_date_order_floor_this_autumn() {
    let mut mailbox = Mailbox::new(appended(100, 300));

    let mut floor = Floor::new(None, 25);
    mailbox.walk(false, &mut floor).unwrap();

    let reply = floor.reply();
    assert_eq!(reply.floor, Some(back(24, 12)), "this autumn's 25th");
    assert_eq!(reply.dates.first(), Some(&back(0, 12)));
    assert_eq!(
        mailbox.dated[..50],
        (351..=400).rev().collect::<Vec<u32>>(),
        "the sample's two parts"
    );
    assert!(
        (1..=16).contains(&mailbox.asked(searched)),
        "a bisection by day: {:?}",
        mailbox.asked
    );
    assert!(
        mailbox.dated[50..].iter().all(|uid| *uid <= 100),
        "then the days the searches found below the sample"
    );
}

/// A sample stops after [`SAMPLE_WIDENINGS`] widenings past its first
/// part, then is checked below.
///
/// [`SAMPLE_WIDENINGS`]: crate::mail::imap::SAMPLE_WIDENINGS
#[test]
fn without_sort_a_sample_is_bounded() {
    let mut mailbox = Mailbox::new(imported(100, 2000));

    let mut floor = Floor::new(None, 50);
    mailbox.walk(false, &mut floor).unwrap();

    assert!(
        mailbox.dated[..800].iter().all(|uid| *uid > 1300),
        "four widenings past the first chunk: the 800 newest UIDs"
    );
    assert_eq!(mailbox.parts()[..5], [50, 50, 100, 200, 400]);
    assert_eq!(
        floor.reply().floor,
        Some(back(49, 12)),
        "this autumn's 50th"
    );
}

/// A step failing ends the walk with its failure.
#[test]
fn a_step_failing_fails_the_walk() {
    let mut floor = Floor::new(None, 50);
    let now = NOW.parse().unwrap();
    let walk = pin!(imap_floor(Io::new(), "INBOX", false, &mut floor, now));
    let mut pump = Pump::<FloorStep, _, _>::new(walk, ReadBufferNone::default());
    let PumpState::Yielded { request, answer } = pump.resume() else {
        panic!("a step asked first");
    };
    assert_eq!(request, FloorAsk::Scoped(Scope::default()));
    answer.reply(FloorRead::Uids(Err("UID SEARCH refused".into())));
    let PumpState::Complete(done) = pump.resume() else {
        panic!("the walk ends");
    };
    assert_eq!(done.unwrap_err().message, "UID SEARCH refused");
}
