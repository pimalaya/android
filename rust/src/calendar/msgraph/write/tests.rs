//! # Graph entry write tests
//!
//! The entry write coroutines driven by hand, each call they ask answered
//! here as Graph answers it for the weekly series of six Mondays: a
//! series created whole and undone, a master patched before its
//! occurrences.

use core::{future::Future, pin::pin};

use io_free::{
    driver::{CoroutineState, Driver},
    io::Io,
};
use io_msgraph::v1::rest::users::events::MsgraphEvent;
use serde_json::{Value, from_value, json, to_value};

use crate::{
    calendar::{
        EventRef,
        edit::write,
        msgraph::write::{
            GraphAsk, GraphCall, GraphReply, graph_entry_update, graph_series_create,
        },
    },
    error::{BridgeError, REFUSED},
};

/// The Mondays of the weekly series `m`.
const DAYS: [&str; 6] = [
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
    mut answer: impl FnMut(&GraphAsk) -> GraphReply,
) -> (Vec<GraphAsk>, Result<T, BridgeError>) {
    let coroutine = pin!(coroutine);
    let mut driver = Driver::<GraphCall, _>::new(coroutine);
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

/// A call as the request it is, and the event or calendar it names.
fn label(ask: &GraphAsk) -> (&'static str, &str) {
    match ask {
        GraphAsk::CreateMaster { calendar, .. } => ("create", calendar),
        GraphAsk::Series(id) => ("series", id),
        GraphAsk::Event(id) => ("get", id),
        GraphAsk::Instances { id, .. } => ("instances", id),
        GraphAsk::Patch { id, .. } => ("patch", id),
        GraphAsk::Remove(id) => ("remove", id),
    }
}

fn labels(asked: &[GraphAsk]) -> Vec<(&'static str, &str)> {
    asked.iter().map(label).collect()
}

/// The body of the `index`th patch asked.
fn patched(asked: &[GraphAsk], index: usize) -> Value {
    let patches: Vec<&MsgraphEvent> = asked
        .iter()
        .filter_map(|ask| match ask {
            GraphAsk::Patch { patch, .. } => Some(&**patch),
            _ => None,
        })
        .collect();
    to_value(patches[index]).unwrap()
}

/// The weekly series `m` of six Mondays at 09:00 UTC, from 5 October
/// 2026, at the revision `ck-0`.
fn weekly() -> MsgraphEvent {
    from_value(json!({
        "id": "m",
        "iCalUId": "uid-m",
        "changeKey": "ck-0",
        "type": "seriesMaster",
        "subject": "Series",
        "start": {"dateTime": "2026-10-05T09:00:00.0000000", "timeZone": "UTC"},
        "end": {"dateTime": "2026-10-05T10:00:00.0000000", "timeZone": "UTC"},
        "recurrence": {
            "pattern": {"type": "weekly", "interval": 1, "daysOfWeek": ["monday"]},
            "range": {"type": "numbered", "startDate": "2026-10-05", "numberOfOccurrences": 6},
        },
    }))
    .unwrap()
}

/// The plain instance of the occurrence of `m` on `day`.
fn instance(day: &str) -> MsgraphEvent {
    from_value(json!({
        "id": format!("m-{day}"),
        "changeKey": format!("ck-m-{day}"),
        "type": "occurrence",
        "seriesMasterId": "m",
        "originalStart": format!("{day}T09:00:00Z"),
        "subject": "Series",
        "start": {"dateTime": format!("{day}T09:00:00.0000000"), "timeZone": "UTC"},
        "end": {"dateTime": format!("{day}T09:30:00.0000000"), "timeZone": "UTC"},
    }))
    .unwrap()
}

/// The instances of `m` a window `[start, end)` lists.
fn window(start: &str, end: &str) -> Vec<MsgraphEvent> {
    DAYS.iter()
        .map(|day| instance(day))
        .filter(|instance| {
            let original = instance.original_start.as_deref().unwrap();
            original >= start && original < end
        })
        .collect()
}

/// `m` as a patch answers it, at the revision `ck-1`.
fn patched_m() -> MsgraphEvent {
    MsgraphEvent {
        change_key: Some("ck-1".into()),
        ..weekly()
    }
}

/// The weekly series as a new object, Ada invited: the 26 October
/// excluded, and an override named by `recurrence_id` moving the 19
/// October to 10:00.
fn new_series(recurrence_id: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//Android//EN\r\n\
         BEGIN:VEVENT\r\nUID:uid-m\r\nDTSTAMP:20261001T080000Z\r\n\
         DTSTART:20261005T090000Z\r\nDTEND:20261005T100000Z\r\nSUMMARY:Series\r\n\
         RRULE:FREQ=WEEKLY;COUNT=6\r\nEXDATE:20261026T090000Z\r\n\
         ORGANIZER:mailto:jane@example.com\r\nATTENDEE:mailto:ada@example.com\r\n\
         END:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:uid-m\r\nDTSTAMP:20261001T080000Z\r\n{recurrence_id}\r\n\
         DTSTART:20261019T100000Z\r\nDTEND:20261019T103000Z\r\nSUMMARY:Series\r\n\
         ORGANIZER:mailto:jane@example.com\r\nATTENDEE:mailto:ada@example.com\r\n\
         END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

/// Graph filing a new series as `m` in its weekly shape: what it answers
/// each call of a create, `failing` failing the attendees' patch.
fn filing_m(failing: bool) -> impl FnMut(&GraphAsk) -> GraphReply {
    move |ask| match ask {
        GraphAsk::CreateMaster { .. } => GraphReply::Created(Ok(EventRef {
            id: "m".into(),
            etag: Some("ck-0".into()),
        })),
        GraphAsk::Series(_) => GraphReply::Series(Ok((weekly(), Vec::new()))),
        GraphAsk::Event(_) => GraphReply::Event(Ok(patched_m())),
        GraphAsk::Instances { start, end, .. } => GraphReply::Instances(Ok(window(start, end))),
        GraphAsk::Patch { id, .. } if failing && id == "m" => GraphReply::Event(Err(BridgeError {
            message: "unavailable".into(),
            status: Some(503),
            ..Default::default()
        })),
        GraphAsk::Patch { .. } => GraphReply::Event(Ok(patched_m())),
        GraphAsk::Remove(_) => GraphReply::Removed(Ok(())),
    }
}

/// A series is created whole: the master without its attendees, its
/// occurrences through their instances, then its attendees, so they are
/// invited once.
#[test]
fn a_new_series_is_created_whole_its_attendees_last() {
    let ical = new_series("RECURRENCE-ID:20261019T090000Z");

    let (asked, created) = drive(
        graph_series_create(Io::new(), "cal", &ical),
        filing_m(false),
    );

    let created = created.unwrap();
    assert_eq!(created.id, "m");
    assert_eq!(created.etag.as_deref(), Some("ck-1"));
    assert_eq!(
        labels(&asked),
        [
            ("create", "cal"),
            ("series", "m"),
            ("instances", "m"),
            ("patch", "m-2026-10-19"),
            ("instances", "m"),
            ("remove", "m-2026-10-26"),
            ("get", "m"),
            ("patch", "m"),
        ]
    );
    let GraphAsk::CreateMaster { ical: master, .. } = &asked[0] else {
        panic!("{asked:?}");
    };
    assert!(!master.contains("ATTENDEE"), "{master}");
    assert_eq!(
        patched(&asked, 0)["start"]["dateTime"],
        "2026-10-19T10:00:00"
    );
    assert!(patched(&asked, 0).get("attendees").is_none());
    let invited = &patched(&asked, 1)["attendees"][0]["emailAddress"]["address"];
    assert_eq!(invited, "ada@example.com");
}

/// An override of no occurrence the series has refuses the create once
/// the other occurrences are written, the master deleted again and
/// nobody invited.
#[test]
fn a_new_series_overriding_no_occurrence_is_refused_and_deleted() {
    let ical = new_series("RECURRENCE-ID:20261020T090000Z");

    let (asked, created) = drive(
        graph_series_create(Io::new(), "cal", &ical),
        filing_m(false),
    );

    let refused = created.err().expect("a refused create");
    assert_eq!(refused.status, Some(REFUSED), "{}", refused.message);
    let labels = labels(&asked);
    assert_eq!(labels.first(), Some(&("create", "cal")));
    assert_eq!(labels.last(), Some(&("remove", "m")));
    assert!(!labels.contains(&("patch", "m")), "nobody invited");
}

/// A series whose attendees could not be added is deleted again, and the
/// create waits (412).
#[test]
fn a_new_series_whose_attendees_fail_is_deleted_again() {
    let ical = new_series("RECURRENCE-ID:20261019T090000Z");

    let (asked, created) = drive(graph_series_create(Io::new(), "cal", &ical), filing_m(true));

    assert_eq!(created.err().map(|err| err.status), Some(Some(412)));
    assert_eq!(asked.last().map(label), Some(("remove", "m")));
}

/// The master is patched first, then the series read again (Exchange
/// drops the exceptions when a pattern moves), then the occurrence
/// through its instance, the master's revision read last.
#[test]
fn an_edit_of_the_series_and_one_occurrence_writes_both() {
    let renamed = write(
        &weekly().to_ical_series(&[]),
        &json!({"scope": "all", "summary": "Renamed"}).to_string(),
    )
    .unwrap();
    let moved = json!({
        "scope": "this",
        "recurrenceId": "20261026T090000",
        "start": {"time": "20261026T110000"},
        "end": {"time": "20261026T113000"},
    });
    let staged = write(&renamed, &moved.to_string()).unwrap();

    let (asked, written) = drive(
        graph_entry_update(Io::new(), "m", &staged, Some("ck-0")),
        filing_m(false),
    );

    assert_eq!(written.unwrap().as_deref(), Some("ck-1"));
    assert_eq!(
        labels(&asked),
        [
            ("series", "m"),
            ("patch", "m"),
            ("series", "m"),
            ("instances", "m"),
            ("patch", "m-2026-10-26"),
            ("get", "m"),
        ]
    );
    assert_eq!(patched(&asked, 0)["subject"], "Renamed");
    assert!(patched(&asked, 0).get("start").is_none());
}

/// An edit against a series that moved since `if_match` writes nothing.
#[test]
fn an_edit_of_a_series_that_moved_writes_nothing() {
    let staged = weekly().to_ical_series(&[]);

    let (asked, written) = drive(
        graph_entry_update(Io::new(), "m", &staged, Some("ck-9")),
        filing_m(false),
    );

    assert_eq!(written.err().map(|err| err.status), Some(Some(412)));
    assert_eq!(labels(&asked), [("series", "m")]);
}
