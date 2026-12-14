//! # Google entry write tests
//!
//! The entry write coroutines driven by hand, each call they ask answered
//! here as one Google calendar answers it: a series created whole and
//! undone, a master written before its occurrences.

use core::{future::Future, pin::pin};

use io_free::{
    driver::{CoroutineState, Driver},
    io::Io,
};
use io_gcal::v3::rest::events::{GcalEvent, GcalSendUpdates};
use serde_json::{Value, from_value, json, to_value};

use crate::{
    calendar::{
        gcal::{
            addresses, entry,
            write::{GcalAsk, GcalCall, GcalReply, gcal_entry_update, gcal_series_create},
        },
        series::remove,
    },
    error::{BridgeError, REFUSED},
};

/// The Mondays of the weekly series `m`.
const MONDAYS: [&str; 6] = [
    "2026-10-05",
    "2026-10-12",
    "2026-10-19",
    "2026-10-26",
    "2026-11-02",
    "2026-11-09",
];

/// Drives `coroutine`, `answer` answering each call: the calls asked, in
/// order, and what the write answered.
fn drive<T>(
    coroutine: impl Future<Output = Result<T, BridgeError>>,
    mut answer: impl FnMut(&GcalAsk) -> GcalReply,
) -> (Vec<GcalAsk>, Result<T, BridgeError>) {
    let coroutine = pin!(coroutine);
    let mut driver = Driver::<GcalCall, _>::new(coroutine);
    let mut asked = Vec::new();
    let mut reply = None;
    loop {
        match driver.resume(reply.take()) {
            CoroutineState::Complete(written) => return (asked, written),
            CoroutineState::Yielded(ask) => {
                reply = Some(answer(&ask));
                asked.push(ask);
            }
            _ => panic!("an entry write peeks at no stream"),
        }
    }
}

/// A call as the request it is, and the event it names.
fn label(ask: &GcalAsk) -> (&'static str, &str) {
    match ask {
        GcalAsk::Insert { .. } => ("insert", ""),
        GcalAsk::Held(_) => ("held", ""),
        GcalAsk::Import(_) => ("import", ""),
        GcalAsk::Series(id) => ("series", id),
        GcalAsk::Event(id) => ("get", id),
        GcalAsk::Instances { id, .. } => ("instances", id),
        GcalAsk::Update { id, .. } => ("update", id),
        GcalAsk::Delete { id, .. } => ("delete", id),
    }
}

fn labels(asked: &[GcalAsk]) -> Vec<(&'static str, &str)> {
    asked.iter().map(label).collect()
}

/// Who each write had Google notify, in order.
fn notified(asked: &[GcalAsk]) -> Vec<GcalSendUpdates> {
    asked
        .iter()
        .filter_map(|ask| match ask {
            GcalAsk::Insert { send_updates, .. }
            | GcalAsk::Update { send_updates, .. }
            | GcalAsk::Delete { send_updates, .. } => Some(*send_updates),
            _ => None,
        })
        .collect()
}

/// The body of the `index`th update asked.
fn updated(asked: &[GcalAsk], index: usize) -> Value {
    let events: Vec<&GcalEvent> = asked
        .iter()
        .filter_map(|ask| match ask {
            GcalAsk::Update { event, .. } => Some(&**event),
            _ => None,
        })
        .collect();
    to_value(events[index]).unwrap()
}

/// The occurrence of the series `m` on `day`, as an unchanged window
/// lists it.
fn occurrence(day: &str) -> GcalEvent {
    let stamp = day.replace('-', "");
    from_value(json!({
        "id": format!("m_{stamp}T090000Z"),
        "etag": format!("\"{stamp}\""),
        "iCalUID": "uid-m",
        "recurringEventId": "m",
        "originalStartTime": {"dateTime": format!("{day}T09:00:00Z"), "timeZone": "UTC"},
        "summary": "Series",
        "start": {"dateTime": format!("{day}T09:00:00Z"), "timeZone": "UTC"},
        "end": {"dateTime": format!("{day}T09:30:00Z"), "timeZone": "UTC"},
    }))
    .unwrap()
}

/// The instances of the series `m` a window `[start, end)` lists.
fn window(start: &str, end: &str) -> Vec<GcalEvent> {
    MONDAYS
        .iter()
        .map(|day| occurrence(day))
        .filter(|instance| {
            let original = instance.original_start_time.as_ref().unwrap();
            let original = original.date_time.as_deref().unwrap();
            original >= start && original < end
        })
        .collect()
}

/// A weekly series of six Mondays at 09:00 UTC, from 5 October 2026.
fn weekly_master() -> GcalEvent {
    from_value(json!({
        "id": "m",
        "etag": "\"1\"",
        "iCalUID": "uid-m",
        "summary": "Series",
        "start": {"dateTime": "2026-10-05T09:00:00Z", "timeZone": "UTC"},
        "end": {"dateTime": "2026-10-05T09:30:00Z", "timeZone": "UTC"},
        "recurrence": ["RRULE:FREQ=WEEKLY;COUNT=6"],
    }))
    .unwrap()
}

/// `event` as Google answers a write of it: filed as `m`, at a new ETag.
fn filed(event: &GcalEvent) -> GcalEvent {
    GcalEvent {
        id: Some("m".into()),
        etag: Some("\"2\"".into()),
        ..event.clone()
    }
}

/// Jane's addresses on her primary calendar.
fn jane() -> Vec<String> {
    addresses("jane@example.com", "jane@example.com")
}

/// The weekly series as a new object Jane organizes, Ada invited: the 26
/// October excluded, and an override named by `recurrence_id` moving the
/// 19 October to 10:00.
fn new_series(recurrence_id: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//Android//EN\r\n\
         BEGIN:VEVENT\r\nUID:uid-m\r\nDTSTAMP:20261001T080000Z\r\n\
         DTSTART:20261005T090000Z\r\nDTEND:20261005T093000Z\r\nSUMMARY:Series\r\n\
         RRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE:20261026T090000Z\r\n\
         ORGANIZER:mailto:jane@example.com\r\nATTENDEE:mailto:ada@example.com\r\n\
         END:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:uid-m\r\nDTSTAMP:20261001T080000Z\r\n{recurrence_id}\r\n\
         DTSTART:20261019T100000Z\r\nDTEND:20261019T103000Z\r\nSUMMARY:Series\r\n\
         ORGANIZER:mailto:jane@example.com\r\nATTENDEE:mailto:ada@example.com\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// A calendar filing a new series as `m`: what it answers each call of a
/// create, the series read back as created, `failing` failing the
/// guests' update.
fn filing_m(failing: bool) -> impl FnMut(&GcalAsk) -> GcalReply {
    let mut created = None;
    move |ask| match ask {
        GcalAsk::Insert { event, .. } | GcalAsk::Import(event) => {
            let event = filed(event);
            created = Some(event.clone());
            GcalReply::Event(Ok(event))
        }
        GcalAsk::Series(_) => GcalReply::Series(Ok((created.clone().unwrap(), Vec::new()))),
        GcalAsk::Event(_) => GcalReply::Event(Ok(created.clone().unwrap())),
        GcalAsk::Instances { start, end, .. } => GcalReply::Instances(Ok(window(start, end))),
        GcalAsk::Update { id, .. } if failing && id == "m" => GcalReply::Event(Err(BridgeError {
            message: "unavailable".into(),
            status: Some(503),
            ..Default::default()
        })),
        GcalAsk::Update { event, .. } => GcalReply::Event(Ok(filed(event))),
        GcalAsk::Delete { .. } => GcalReply::Deleted(Ok(())),
        GcalAsk::Held(_) => panic!("nothing was inserted twice"),
    }
}

/// A series is created whole: inserted without its guests and telling
/// nobody, its moved occurrence written through its instance, then its
/// guests invited once, the series read back after each pass.
#[test]
fn a_new_series_is_created_whole_its_guests_invited_last() {
    let ical = new_series("RECURRENCE-ID:20261019T090000Z");

    let (asked, created) = drive(
        gcal_series_create(Io::new(), "jane@example.com", &ical, &jane()),
        filing_m(false),
    );

    assert_eq!(created.unwrap().id, "m");
    assert_eq!(
        labels(&asked),
        [
            ("insert", ""),
            ("series", "m"),
            ("instances", "m"),
            ("update", "m_20261019T090000Z"),
            ("series", "m"),
            ("get", "m"),
            ("update", "m"),
            ("series", "m"),
        ]
    );
    let none = GcalSendUpdates::None;
    assert_eq!(notified(&asked), [none, none, GcalSendUpdates::All]);
    let GcalAsk::Insert { event, .. } = &asked[0] else {
        panic!("{asked:?}");
    };
    assert!(to_value(&**event).unwrap().get("attendees").is_none());
    assert_eq!(
        updated(&asked, 0)["start"]["dateTime"],
        "2026-10-19T10:00:00Z"
    );
    assert!(updated(&asked, 0).get("attendees").is_none());
    assert_eq!(
        updated(&asked, 1)["attendees"][0]["email"],
        "ada@example.com"
    );
}

/// An override of no occurrence the series has refuses the create, the
/// series deleted again before anyone was told.
#[test]
fn a_new_series_overriding_no_occurrence_is_refused_and_deleted() {
    let ical = new_series("RECURRENCE-ID:20261020T090000Z");

    let (asked, created) = drive(
        gcal_series_create(Io::new(), "jane@example.com", &ical, &jane()),
        filing_m(false),
    );

    let refused = created.err().expect("a refused create");
    assert_eq!(refused.status, Some(REFUSED), "{}", refused.message);
    assert_eq!(
        labels(&asked),
        [
            ("insert", ""),
            ("series", "m"),
            ("instances", "m"),
            ("delete", "m"),
        ]
    );
    assert_eq!(
        notified(&asked),
        [GcalSendUpdates::None, GcalSendUpdates::None]
    );
}

/// A series whose guests could not be added is deleted again telling
/// them, since the update may have invited them, and the create waits
/// (412).
#[test]
fn a_new_series_whose_guests_fail_is_deleted_telling_them() {
    let ical = new_series("RECURRENCE-ID:20261019T090000Z");

    let (asked, created) = drive(
        gcal_series_create(Io::new(), "jane@example.com", &ical, &jane()),
        filing_m(true),
    );

    assert_eq!(created.err().map(|err| err.status), Some(Some(412)));
    assert_eq!(asked.last().map(label), Some(("delete", "m")));
    assert_eq!(notified(&asked).last(), Some(&GcalSendUpdates::All));
}

/// A meeting whose insert is answered 409 (a create run again after its
/// answer was lost) is the event already filed under its `iCalUID`.
#[test]
fn an_insert_answered_409_is_the_event_already_held() {
    let ical = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//Android//EN\r\n\
         BEGIN:VEVENT\r\nUID:lunch\r\nDTSTAMP:20261009T080000Z\r\n\
         DTSTART:20261012T120000Z\r\nDTEND:20261012T130000Z\r\nSUMMARY:Lunch\r\n\
         ORGANIZER:mailto:jane@example.com\r\nATTENDEE:mailto:ada@example.com\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n";

    let (asked, created) = drive(
        gcal_series_create(Io::new(), "jane@example.com", ical, &jane()),
        |ask| match ask {
            GcalAsk::Insert { .. } => GcalReply::Event(Err(BridgeError {
                message: "duplicate".into(),
                status: Some(409),
                ..Default::default()
            })),
            GcalAsk::Held(event) => GcalReply::Held(Some(GcalEvent {
                id: Some("held".into()),
                etag: Some("\"7\"".into()),
                ..(**event).clone()
            })),
            other => panic!("unexpected {other:?}"),
        },
    );

    assert_eq!(created.unwrap().id, "held");
    assert_eq!(labels(&asked), [("insert", ""), ("held", "")]);
}

/// Google takes the `EXDATE` in the master's recurrence, and the
/// instance a window still lists is deleted besides, the series read
/// again since the master moved.
#[test]
fn an_occurrence_deleted_alone_deletes_its_instance() {
    let base = entry(weekly_master(), &[]).ical;
    let edit = json!({"scope": "this", "recurrenceId": "20261026T090000"}).to_string();
    let staged = remove(&base, &edit).unwrap().unwrap();

    let (asked, written) = drive(
        gcal_entry_update(Io::new(), "m", &staged, Some("\"1\""), &[]),
        |ask| match ask {
            GcalAsk::Series(_) => GcalReply::Series(Ok((weekly_master(), Vec::new()))),
            GcalAsk::Update { event, .. } => GcalReply::Event(Ok(filed(event))),
            GcalAsk::Instances { start, end, .. } => GcalReply::Instances(Ok(window(start, end))),
            GcalAsk::Delete { .. } => GcalReply::Deleted(Ok(())),
            other => panic!("unexpected {other:?}"),
        },
    );

    written.unwrap();
    assert_eq!(
        labels(&asked),
        [
            ("series", "m"),
            ("update", "m"),
            ("series", "m"),
            ("instances", "m"),
            ("delete", "m_20261026T090000Z"),
            ("series", "m"),
        ]
    );
    assert!(
        updated(&asked, 0)["recurrence"][1]
            .as_str()
            .unwrap()
            .starts_with("EXDATE")
    );
}

/// An edit against a series that moved since `if_match` writes nothing.
#[test]
fn an_edit_of_a_series_that_moved_writes_nothing() {
    let base = entry(weekly_master(), &[]).ical;

    let (asked, written) = drive(
        gcal_entry_update(Io::new(), "m", &base, Some("\"0\""), &[]),
        |_| GcalReply::Series(Ok((weekly_master(), Vec::new()))),
    );

    assert_eq!(written.err().map(|err| err.status), Some(Some(412)));
    assert_eq!(labels(&asked), [("series", "m")]);
}
