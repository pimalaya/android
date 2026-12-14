//! # Microsoft Graph calendar tests
//!
//! The [`Msgraph`] calendar verbs' own decisions over hand-built
//! io-msgraph values: the create's transaction, the calendar listing,
//! the `$batch` entry read and the entry write. The writes whose order
//! matters are driven by hand in the tests of
//! [`write`](crate::calendar::msgraph::write).

use std::pin::pin;

use core::future::Future;

use io_free::{
    buffer::ReadBufferNone,
    pump::{Pump, PumpState},
};
use io_http::coroutine::{Http, HttpYield};
use io_msgraph::v1::{
    field::MsgraphField,
    rest::{
        batch::MsgraphBatchResponse,
        users::events::{
            MsgraphPatternedRecurrence, MsgraphRecurrenceRange, MsgraphRecurrenceRangeType,
        },
    },
};
use serde_json::{Value, from_value, json, to_value};

use crate::{
    calendar::{
        edit::write,
        msgraph::*,
        occurrence::{OccurrenceChange, occurrence_changes},
        series::remove,
    },
    client::Auth,
    error::parts_failure,
};

/// A create sent again after a lost answer names the same transaction,
/// another create another one.
#[test]
fn a_create_names_one_transaction_per_object() {
    let ical = "BEGIN:VCALENDAR\r\nBEGIN:VEVENT\r\nUID:u1\r\nSUMMARY:Lunch\r\n\
                DTSTART:20261012T120000Z\r\nDTEND:20261012T130000Z\r\nEND:VEVENT\r\n\
                END:VCALENDAR\r\n";
    let other = ical.replace("Lunch", "Dinner");
    let event = MsgraphEvent::create_from_ical(ical.as_bytes()).unwrap();

    let first = create_body(&event, ical);
    let again = create_body(&event, ical);
    let id = first["transactionId"].as_str().unwrap();

    assert_eq!(id.len(), 32);
    assert_eq!(again["transactionId"], first["transactionId"]);
    assert_ne!(
        create_body(&event, &other)["transactionId"],
        first["transactionId"]
    );
    assert_eq!(first["subject"], "Lunch");
}

/// The default calendar says so; a calendar shared read only takes
/// no event.
#[test]
fn the_default_calendar_is_the_one_graph_names() {
    let listed = |calendar| graph_calendar(from_value(calendar).unwrap()).unwrap();
    let default = listed(json!({
        "id": "AAA", "name": "Calendar", "isDefaultCalendar": true, "canEdit": true,
    }));
    let shared = listed(json!({
        "id": "BBB", "name": "Boss", "isDefaultCalendar": false, "canEdit": false,
    }));

    assert_eq!(default.role, "default");
    assert!(default.writable);
    assert_eq!(shared.role, "");
    assert!(!shared.writable);
}

fn event(id: &str, change_key: &str) -> MsgraphEvent {
    MsgraphEvent {
        id: id.into(),
        change_key: Some(change_key.into()),
        ..Default::default()
    }
}

#[test]
fn an_event_repeated_across_pages_lists_once() {
    let events = vec![event("A", "1"), event("B", "1"), event("B", "1")];
    let ids: Vec<String> = unique(events)
        .unwrap()
        .into_iter()
        .map(|event| event.id)
        .collect();

    assert_eq!(ids, ["A", "B"]);
    assert!(unique(vec![event("A", "1"), event("A", "2")]).is_err());
}

#[test]
fn a_write_against_a_moved_event_answers_412() {
    let current = event("e1", "v2");

    assert!(check_revision("e1", &current, Some("v2")).is_ok());
    assert!(check_revision("e1", &current, None).is_ok());
    assert_eq!(
        check_revision("e1", &current, Some("v1"))
            .unwrap_err()
            .status,
        Some(412)
    );
}

#[test]
fn an_open_series_is_read_around_today() {
    let series = MsgraphEvent {
        recurrence: MsgraphField::Set(MsgraphPatternedRecurrence {
            range: MsgraphRecurrenceRange {
                range_type: Some(MsgraphRecurrenceRangeType::NoEnd),
                start_date: Some("1604-03-12".into()),
                end_date: Some("0001-01-01".into()),
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let today: Date = "2026-10-04".parse().unwrap();
    let pair = |from: &str, to: &str| (format!("{from}T00:00:00Z"), format!("{to}T00:00:00Z"));

    assert_eq!(
        series_windows(&series, today).unwrap(),
        [
            pair("2021-10-04", "2026-10-03"),
            pair("2026-10-03", "2031-10-02"),
            pair("2031-10-02", "2031-10-04"),
        ]
    );
}

#[test]
fn a_bounded_series_is_read_around_today() {
    let series = |from: &str, to: &str| MsgraphEvent {
        recurrence: MsgraphField::Set(MsgraphPatternedRecurrence {
            range: MsgraphRecurrenceRange {
                range_type: Some(MsgraphRecurrenceRangeType::EndDate),
                start_date: Some(from.into()),
                end_date: Some(to.into()),
                ..Default::default()
            },
            ..Default::default()
        }),
        ..Default::default()
    };
    let today: Date = "2026-10-04".parse().unwrap();
    let pair = |from: &str, to: &str| (format!("{from}T00:00:00Z"), format!("{to}T00:00:00Z"));

    assert_eq!(
        series_windows(&series("1601-01-01", "9000-12-31"), today).unwrap(),
        [
            pair("2021-10-04", "2026-10-03"),
            pair("2026-10-03", "2031-10-02"),
            pair("2031-10-02", "2031-10-05"),
        ]
    );
    assert_eq!(
        series_windows(&series("2026-01-01", "2026-03-31"), today).unwrap(),
        [pair("2026-01-01", "2026-04-01")]
    );
    assert!(
        series_windows(&series("1990-01-01", "2000-12-31"), today)
            .unwrap()
            .is_empty()
    );
}

/// A weekly series of six Mondays at 09:00 UTC from 5 October 2026.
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

const DAYS: [&str; 6] = [
    "2026-10-05",
    "2026-10-12",
    "2026-10-19",
    "2026-10-26",
    "2026-11-02",
    "2026-11-09",
];

/// The instance of the occurrence on `day`, starting at `hour` under
/// `subject`: an exception unless it is the series' own.
fn instance(day: &str, hour: &str, subject: &str) -> MsgraphEvent {
    let kind = match (hour, subject) {
        ("09", "Series") => "occurrence",
        _ => "exception",
    };
    from_value(json!({
        "id": format!("m-{day}"),
        "changeKey": format!("ck-m-{day}"),
        "type": kind,
        "seriesMasterId": "m",
        "originalStart": format!("{day}T09:00:00Z"),
        "subject": subject,
        "start": {"dateTime": format!("{day}T{hour}:00:00.0000000"), "timeZone": "UTC"},
        "end": {"dateTime": format!("{day}T{hour}:30:00.0000000"), "timeZone": "UTC"},
    }))
    .unwrap()
}

/// Every instance a window listing of the weekly series answers, as it
/// would be were none changed.
fn plain_window() -> Vec<MsgraphEvent> {
    DAYS.iter()
        .map(|day| instance(day, "09", "Series"))
        .collect()
}

/// One entry as Graph serves it: the series `master` with the
/// `exceptions` read with it.
fn series_ical(master: &MsgraphEvent, exceptions: &[MsgraphEvent]) -> String {
    let held: Vec<&MsgraphEvent> = exceptions.iter().collect();
    master.to_ical_series(&held)
}

/// A lone event at its `changeKey`.
fn lone(id: &str) -> MsgraphEvent {
    from_value(json!({
        "id": id,
        "iCalUId": format!("uid-{id}"),
        "changeKey": format!("ck-{id}"),
        "type": "singleInstance",
        "subject": format!("Event {id}"),
        "start": {"dateTime": "2026-10-08T09:00:00.0000000", "timeZone": "UTC"},
        "end": {"dateTime": "2026-10-08T10:00:00.0000000", "timeZone": "UTC"},
    }))
    .unwrap()
}

/// A weekly series begun in 2020 that never ends: three windows around
/// 7 October 2026 (2021 to 2026, 2026 to 2031, and the last days).
fn open_series(id: &str) -> MsgraphEvent {
    from_value(json!({
        "id": id,
        "iCalUId": format!("uid-{id}"),
        "changeKey": format!("ck-{id}"),
        "type": "seriesMaster",
        "subject": format!("Series {id}"),
        "start": {"dateTime": "2020-01-06T09:00:00.0000000", "timeZone": "UTC"},
        "end": {"dateTime": "2020-01-06T10:00:00.0000000", "timeZone": "UTC"},
        "recurrence": {
            "pattern": {"type": "weekly", "interval": 1, "daysOfWeek": ["monday"]},
            "range": {"type": "noEnd", "startDate": "2020-01-06"},
        },
    }))
    .unwrap()
}

/// The entry a read builds holds the master at its `changeKey`, with each
/// exception its windows listed once: the plain occurrences and a repeat
/// across a page boundary leave it as the one-by-one read built it.
#[test]
fn a_batched_read_builds_the_entries_the_one_by_one_read_built() {
    let master = weekly();
    let moved = instance("2026-10-12", "10", "Moved");
    let mut listed = plain_window();
    listed[1] = moved.clone();
    listed.push(moved.clone());

    let read = entry(master.clone(), listed).unwrap();

    assert_eq!(read.id, "m");
    assert_eq!(read.etag.as_deref(), Some("ck-0"));
    assert_eq!(read.ical, series_ical(&master, &[moved]));
    assert_eq!(read.ical.matches("RECURRENCE-ID").count(), 1);
}

/// A `$batch` reply of `status` with `body`.
fn reply(status: u16, body: Value) -> Option<MsgraphBatchResponse> {
    Some(MsgraphBatchResponse {
        id: "0".into(),
        status,
        body: Some(body),
        ..Default::default()
    })
}

/// A reply the batch could not serve (none, throttled, failed or
/// unreadable) is read again alone; one served is read as it is.
#[test]
fn a_batch_graph_could_not_serve_is_read_again_alone() {
    let read = |reply| batch_reply::<MsgraphEvent>(reply);
    let throttled = json!({"error": {"code": "TooManyRequests"}});

    assert!(matches!(read(None), BatchReply::Alone));
    assert!(matches!(read(reply(429, throttled)), BatchReply::Alone));
    assert!(matches!(read(reply(500, json!({}))), BatchReply::Alone));
    assert!(matches!(read(reply(200, json!([1]))), BatchReply::Alone));
    let BatchReply::Read(event) = read(reply(200, to_value(lone("a")).unwrap())) else {
        panic!("a served reply is not read");
    };
    assert_eq!(event.id, "a");
}

/// Every series read costs one instance listing a window, in window
/// order; a lone event, one gone or a series without a readable range
/// costs none. The listings then ride `$batch`es of 20 as the event reads
/// do ([`crate::client::msgraph::batched`]).
#[test]
fn a_series_costs_one_listing_a_window() {
    let today: Date = "2026-10-07".parse().unwrap();
    let ids = ["s0", "a1", "gone", "s3", "bare"];
    let mut bare = lone("bare");
    bare.event_type = Some(MsgraphEventType::SeriesMaster);
    let masters = [
        Some(open_series("s0")),
        Some(lone("a1")),
        None,
        Some(open_series("s3")),
        Some(bare),
    ];

    let jobs = jobs(&ids, &masters, today).unwrap();

    let indexes: Vec<usize> = jobs.iter().map(|(index, _)| *index).collect();
    assert_eq!(indexes, [0, 0, 0, 3, 3, 3]);
    let windows = series_windows(&open_series("s0"), today).unwrap();
    let (start, end) = &windows[1];
    assert_eq!(jobs[1].1, instances_url("s0", start, end).unwrap());
}

/// An event a batch answers gone (404) is left out of the read.
#[test]
fn an_event_gone_since_the_listing_is_left_out() {
    let gone = json!({"error": {"code": "ErrorItemNotFound"}});
    assert!(matches!(
        batch_reply::<MsgraphEvent>(reply(404, gone)),
        BatchReply::Gone
    ));

    let read = entries(
        vec![Some(lone("a1")), None, Some(lone("a8"))],
        vec![Vec::new(), Vec::new(), Vec::new()],
        &[false, false, false],
    )
    .unwrap();

    let ids: Vec<&str> = read.iter().map(|event| event.id.as_str()).collect();
    assert_eq!(ids, ["a1", "a8"]);
}

/// A series whose instances a window answers gone was deleted since its
/// read: the whole entry is left out.
#[test]
fn a_series_deleted_between_its_read_and_its_instances_is_left_out() {
    let read = entries(
        vec![Some(open_series("s0")), Some(lone("a1"))],
        vec![Vec::new(), Vec::new()],
        &[true, false],
    )
    .unwrap();

    let ids: Vec<&str> = read.iter().map(|event| event.id.as_str()).collect();
    assert_eq!(ids, ["a1"]);
}

/// A window listing is read page by page until no next link is left.
#[test]
fn a_window_of_several_pages_is_read_to_its_end() {
    let page = |days: &[&str], next: Option<&str>| -> MsgraphEventListResponse {
        let value: Vec<MsgraphEvent> = days
            .iter()
            .map(|day| instance(day, "10", "Moved"))
            .collect();
        from_value(json!({ "value": value, "@odata.nextLink": next })).unwrap()
    };
    let first = page(
        &DAYS[..2],
        Some("https://graph.microsoft.com/v1.0/next?$skip=2"),
    );
    let mut asked = Vec::new();

    let read = pages(first, |link| {
        asked.push(link.to_string());
        Ok(match asked.len() {
            1 => page(
                &DAYS[2..4],
                Some("https://graph.microsoft.com/v1.0/next?$skip=4"),
            ),
            _ => page(&DAYS[4..], None),
        })
    })
    .unwrap();

    assert_eq!(read.len(), 6);
    assert_eq!(asked.len(), 2, "the next links followed");
    assert_eq!(asked[1], "https://graph.microsoft.com/v1.0/next?$skip=4");
}

/// The URL the first request of `coroutine` asks for, resumed by hand
/// once.
fn requested<T>(
    coroutine: impl Future<Output = Result<MsgraphSendOutput<T>, MsgraphSendError>>,
) -> Url {
    let coroutine = pin!(coroutine);
    let mut pump = Pump::<Http, _, _>::new(coroutine, ReadBufferNone::default());
    match pump.resume() {
        PumpState::Yielded {
            request: HttpYield::Send(params),
            ..
        } => params.request.url,
        _ => panic!("no request sent"),
    }
}

/// A read riding a `$batch` asks what io-msgraph's own reads ask: the
/// event with its stash, a window of instances by its first page.
#[test]
fn a_batched_read_asks_what_the_single_reads_ask() {
    let auth = Auth::bearer("token");

    let single = requested(msgraph_event_get(
        IO,
        &auth,
        "me",
        "AAMk-1=",
        Some(MSGRAPH_EVENT_ICAL_SELECT),
        Some(MSGRAPH_EVENT_STASH_EXPAND),
    ));
    assert_eq!(single, event_url("AAMk-1=").unwrap());

    let params = MsgraphEventListParams {
        top: Some(PAGE_SIZE),
        select: Some(MSGRAPH_EVENT_ICAL_SELECT),
        ..Default::default()
    };
    let start = "2021-10-07T00:00:00Z";
    let end = "2026-10-06T00:00:00Z";
    let single = requested(msgraph_event_instance_list(
        IO, &auth, "me", "AAMk-1=", start, end, &params,
    ));
    assert_eq!(single, instances_url("AAMk-1=", start, end).unwrap());
}

fn this(day: &str, edit: Value) -> String {
    let mut edit = edit;
    edit["scope"] = json!("this");
    edit["recurrenceId"] = json!(format!("{}T090000", day.replace('-', "")));
    edit.to_string()
}

fn moved(day: &str, hour: &str) -> String {
    let stamp = day.replace('-', "");
    this(
        day,
        json!({
            "start": {"time": format!("{stamp}T{hour}0000")},
            "end": {"time": format!("{stamp}T{hour}3000")},
        }),
    )
}

/// The one occurrence `staged` holds otherwise than the series `master`
/// with `exceptions`.
fn one_change(
    master: &MsgraphEvent,
    exceptions: &[MsgraphEvent],
    staged: &str,
) -> OccurrenceChange {
    let mut changes = occurrence_changes(staged, &series_ical(master, exceptions)).unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    changes.remove(0)
}

/// What writing `change` sends the series' instance standing for it,
/// found among `exceptions`, else in `window`.
fn instance_write(
    master: &MsgraphEvent,
    exceptions: &[MsgraphEvent],
    window: &[MsgraphEvent],
    change: &OccurrenceChange,
) -> Option<InstanceWrite> {
    let instance = held_instance(master, exceptions, change)
        .or_else(|| held_instance(master, window, change))
        .map(|instance| instance.id.clone());
    occurrence_write("m", instance, change).unwrap()
}

/// An occurrence moved alone leaves the master unwritten and patches the
/// instance its window lists with its new times alone.
#[test]
fn an_occurrence_moved_alone_patches_its_instance_alone() {
    let master = weekly();
    let staged = write(&series_ical(&master, &[]), &moved("2026-10-19", "10")).unwrap();

    let plan = entry_plan("m", &staged, &master, &[], Some("ck-0")).unwrap();
    assert!(plan.patch.is_none() && plan.occurrences, "{plan:?}");

    let change = one_change(&master, &[], &staged);
    assert!(held_instance(&master, &[], &change).is_none());
    let Some(InstanceWrite::Patch(instance, patch)) =
        instance_write(&master, &[], &plain_window(), &change)
    else {
        panic!("the instance is not patched");
    };

    assert_eq!(instance, "m-2026-10-19");
    let body = to_value(&patch).unwrap();
    assert_eq!(body["start"]["dateTime"], "2026-10-19T10:00:00");
    assert_eq!(body["end"]["dateTime"], "2026-10-19T10:30:00");
    assert!(body.get("subject").is_none(), "{body}");
    assert!(body.get("recurrence").is_none(), "{body}");
}

#[test]
fn an_occurrence_deleted_alone_deletes_its_instance() {
    let master = weekly();
    let staged = remove(&series_ical(&master, &[]), &this("2026-10-26", json!({})))
        .unwrap()
        .unwrap();

    let plan = entry_plan("m", &staged, &master, &[], Some("ck-0")).unwrap();
    assert!(plan.patch.is_none() && plan.occurrences, "{plan:?}");

    let change = one_change(&master, &[], &staged);
    let write = instance_write(&master, &[], &plain_window(), &change);
    assert!(
        matches!(&write, Some(InstanceWrite::Delete(id)) if id == "m-2026-10-26"),
        "{write:?}"
    );
}

/// An exception is found among those read with the series, no window
/// listed, and patched from what Graph holds of it.
#[test]
fn an_exception_edited_again_is_patched_from_what_graph_holds() {
    let master = weekly();
    let exceptions = [instance("2026-10-12", "10", "Moved")];
    let staged = write(
        &series_ical(&master, &exceptions),
        &this("2026-10-12", json!({"summary": "Moved twice"})),
    )
    .unwrap();

    let change = one_change(&master, &exceptions, &staged);
    let held = held_instance(&master, &exceptions, &change).unwrap();
    assert_eq!(held.id, "m-2026-10-12");
    let Some(InstanceWrite::Patch(_, patch)) = instance_write(&master, &exceptions, &[], &change)
    else {
        panic!("the exception is not patched");
    };

    let body = to_value(&patch).unwrap();
    assert_eq!(body["subject"], "Moved twice");
    assert!(body.get("start").is_none(), "{body}");
}

#[test]
fn an_exception_reverted_is_patched_back_to_the_series() {
    let master = weekly();
    let exceptions = [instance("2026-10-12", "10", "Moved")];
    let staged = master.to_ical();

    let change = one_change(&master, &exceptions, &staged);
    let Some(InstanceWrite::Patch(instance, patch)) =
        instance_write(&master, &exceptions, &[], &change)
    else {
        panic!("the exception is not patched");
    };

    assert_eq!(instance, "m-2026-10-12");
    let body = to_value(&patch).unwrap();
    assert_eq!(body["subject"], "Series");
    assert_eq!(body["start"]["dateTime"], "2026-10-12T09:00:00");
    assert_eq!(body["end"]["dateTime"], "2026-10-12T10:00:00");
}

/// A removal whose occurrence has no instance is done already; an
/// override of no occurrence the series has is refused for good.
#[test]
fn an_occurrence_without_its_instance_is_gone_or_refused() {
    let master = weekly();
    let base = series_ical(&master, &[]);
    let removed = remove(&base, &this("2026-10-26", json!({})))
        .unwrap()
        .unwrap();
    let change = one_change(&master, &[], &removed);
    assert!(occurrence_write("m", None, &change).unwrap().is_none());

    let staged = write(&base, &moved("2026-10-19", "10")).unwrap();
    let change = one_change(&master, &[], &staged);
    let refused = occurrence_write("m", None, &change).unwrap_err();
    assert_eq!(refused.status, Some(REFUSED));
}

/// An occurrence write Graph answered `status`, beside one that landed,
/// as the edit answers it.
fn refused_with(status: u16) -> BridgeError {
    let failure = BridgeError {
        message: format!("Graph returned HTTP {status}"),
        status: Some(status),
        ..Default::default()
    };
    entry_failure("m", parts_failure(vec![failure]).unwrap())
}

/// An occurrence Graph fails leaves the edit staged (412).
#[test]
fn an_occurrence_graph_refuses_leaves_the_edit_staged() {
    assert_eq!(refused_with(500).status, Some(412));
    assert_eq!(refused_with(412).status, Some(412));
}

#[test]
fn an_occurrence_graph_refuses_for_good_refuses_the_edit() {
    let refused = refused_with(400);

    assert_eq!(refused.status, Some(REFUSED));
    assert!(refused.message.contains("for good"), "{}", refused.message);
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

/// A series setting occurrences apart is filed whole, its master first
/// without its attendees; one setting none apart is filed as it is.
#[test]
fn a_series_setting_occurrences_apart_is_filed_whole_and_quiet() {
    let plan = create_plan(&new_series("RECURRENCE-ID:20261019T090000Z")).unwrap();

    assert!(plan.whole);
    let quiet = plan.quiet.unwrap();
    assert!(!quiet.contains("ATTENDEE"), "{quiet}");
    assert!(quiet.contains("EXDATE"), "{quiet}");

    let plain = create_plan(&weekly().to_ical()).unwrap();
    assert!(!plain.whole && plain.quiet.is_none());
}

/// An override of this and future occurrences has no instance to
/// carry it: refused before anything is written.
#[test]
fn a_new_series_overriding_this_and_future_is_refused_unwritten() {
    let ical = new_series("RECURRENCE-ID;RANGE=THISANDFUTURE:20261019T090000Z");

    let refused = create_plan(&ical).err().expect("a refused create");

    assert_eq!(refused.status, Some(REFUSED), "{}", refused.message);
}

/// A series created without all its occurrences, deleted again, answers
/// a refusal when an occurrence was refused for good, 412 otherwise.
#[test]
fn a_series_created_without_all_its_occurrences_says_why() {
    let refused = create_failure("cal", BridgeError::refusal("no instance"));
    let failed = create_failure(
        "cal",
        BridgeError {
            message: "unavailable".into(),
            status: Some(503),
            ..Default::default()
        },
    );

    assert_eq!(refused.status, Some(REFUSED));
    assert!(
        refused.message.contains("deleted again"),
        "{}",
        refused.message
    );
    assert_eq!(failed.status, Some(412));
}

/// A delete of an event Graph no longer holds, read gone (404, 410) or
/// answered gone, is done: nothing is left to delete.
#[test]
fn a_delete_of_an_event_already_gone_is_done() {
    let gone = |status| BridgeError {
        message: "gone".into(),
        status: Some(status),
        ..Default::default()
    };

    assert!(delete_read("m", Err(gone(404))).unwrap().is_none());
    assert!(delete_read("m", Err(gone(410))).unwrap().is_none());
    assert!(delete_read("m", Ok(lone("m"))).unwrap().is_some());
    assert_eq!(
        delete_read("m", Err(gone(500))).unwrap_err().status,
        Some(500)
    );

    assert!(deleted(Err(gone(404))).is_ok());
    assert!(deleted(Err(gone(410))).is_ok());
    assert!(deleted(Ok(())).is_ok());
    assert_eq!(deleted(Err(gone(412))).unwrap_err().status, Some(412));
}
