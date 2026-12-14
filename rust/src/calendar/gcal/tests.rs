//! # Google calendar tests
//!
//! The [`Gcal`] backend's own decisions over hand-built io-gcal values:
//! listings and sync tokens, series and their instances, and each write
//! with who it has Google notify. The writes whose order matters are
//! driven by hand in the tests of [`write`](crate::calendar::gcal::write).

use std::{slice, time::Duration};

use io_gcal::v3::send::GcalApiError;
use serde_json::{Value, from_value, json, to_value};

use crate::{
    calendar::{
        edit::write,
        gcal::*,
        occurrence::{OccurrenceWrite, occurrence_changes},
        series::remove,
    },
    error::{REFUSED, parts_failure},
};

fn listed(entry: Value) -> Option<Calendar> {
    gcal_calendar(from_value(entry).unwrap())
}

/// The primary calendar is the default; a subscribed one is not, and
/// one the user only reads takes no event.
#[test]
fn the_primary_calendar_is_the_default() {
    let primary = listed(json!({
        "id": "jane@example.com", "summary": "Jane",
        "primary": true, "accessRole": "owner",
    }))
    .unwrap();
    let holidays = listed(json!({
        "id": "en.usa#holiday@group.v.calendar.google.com",
        "summary": "Holidays", "accessRole": "reader",
    }))
    .unwrap();
    let shared = listed(json!({
        "id": "team@example.com", "summary": "Team", "accessRole": "writer",
    }))
    .unwrap();

    assert_eq!(primary.role, "default");
    assert!(primary.writable);
    assert_eq!(holidays.role, "");
    assert!(!holidays.writable);
    assert_eq!(shared.role, "");
    assert!(shared.writable);
}

fn event(id: &str, etag: &str, master: Option<&str>) -> GcalEvent {
    GcalEvent {
        id: Some(id.into()),
        etag: Some(etag.into()),
        recurring_event_id: master.map(Into::into),
        ..Default::default()
    }
}

#[test]
fn an_instance_edit_moves_its_entry() {
    let master = event("m", "\"1\"", None);
    let before = revision(&master, &[event("m_1", "\"1\"", Some("m"))]);
    let after = revision(&master, &[event("m_1", "\"2\"", Some("m"))]);

    assert_ne!(before, after);
    assert_eq!(revision(&master, &[]).as_deref(), Some("\"1\""));
}

#[test]
fn a_listing_groups_instances_under_their_master() {
    let mut deleted = event("gone", "\"1\"", None);
    deleted.status = Some(GcalEventStatus::Cancelled);
    let listed = vec![
        event("m_1", "\"1\"", Some("m")),
        event("m", "\"1\"", None),
        event("lone", "\"1\"", None),
        deleted,
    ];

    let grouped: Vec<(String, usize)> = entries(listed)
        .into_iter()
        .map(|(master, instances)| (master.id.unwrap(), instances.len()))
        .collect();

    assert_eq!(grouped, [("lone".into(), 0), ("m".into(), 1)]);
}

#[test]
fn a_listing_names_each_entry_with_its_body() {
    let instance = event("m_1", "\"2\"", Some("m"));
    let listed = vec![
        instance.clone(),
        event("m", "\"1\"", None),
        event("lone", "\"1\"", None),
    ];

    let read: Vec<Event> = entries(listed)
        .into_iter()
        .map(|(master, instances)| entry(master, &instances))
        .collect();

    assert_eq!(read[0].id, "lone");
    assert_eq!(read[0].etag.as_deref(), Some("\"1\""));
    assert_eq!(read[1].id, "m");
    assert_eq!(
        read[1].etag,
        revision(&event("m", "\"1\"", None), &[instance])
    );
    assert!(
        read.iter()
            .all(|entry| entry.ical.contains("BEGIN:VCALENDAR"))
    );
}

fn series_event(id: &str, etag: &str) -> GcalEvent {
    GcalEvent {
        recurrence: vec!["RRULE:FREQ=WEEKLY".into()],
        ical_uid: Some(format!("uid-{id}")),
        ..event(id, etag, None)
    }
}

fn instance(master: &str, day: &str, etag: &str) -> GcalEvent {
    GcalEvent {
        ical_uid: Some(format!("uid-{master}")),
        ..event(&format!("{master}_{day}"), etag, Some(master))
    }
}

fn cancelled(event: GcalEvent) -> GcalEvent {
    GcalEvent {
        status: Some(GcalEventStatus::Cancelled),
        ..event
    }
}

/// The ids of the entries a round reads again.
fn reread(plan: &ChangesPlan) -> Vec<&str> {
    plan.series.keys().map(String::as_str).collect()
}

/// A round listing no change reads nothing, is not complete and keeps
/// the token Google issued.
#[test]
fn a_quiet_calendar_costs_one_listing() {
    let plan = changes_plan(Vec::new());

    assert!(plan.bodies.is_empty() && plan.vanished.is_empty() && plan.series.is_empty());

    let delta = delta(plan.bodies, plan.vanished, Some("token-2".into()), false);
    assert!(!delta.complete);
    assert!(delta.changed.is_empty());
    assert_eq!(delta.token.as_deref(), Some("token-2"));
}

#[test]
fn a_changed_lone_event_comes_whole_with_the_changes() {
    let lone = event("lone", "\"2\"", None);
    let expected = entry(lone.clone(), &[]);

    let plan = changes_plan(vec![lone]);

    assert!(plan.series.is_empty(), "no extra read");
    assert_eq!(plan.bodies.len(), 1);
    assert_eq!(plan.bodies[0].id, "lone");
    assert_eq!(
        (&plan.bodies[0].etag, &plan.bodies[0].ical),
        (&expected.etag, &expected.ical)
    );
}

/// A changed instance names its series to read again by its `iCalUID`,
/// and the listing by that `iCalUID` splits into the master and the
/// instances that belong to it.
#[test]
fn an_instance_edit_reads_its_series_whole_by_its_uid() {
    let plan = changes_plan(vec![instance("m", "20261012", "\"2\"")]);

    assert!(plan.bodies.is_empty());
    assert_eq!(plan.series.get("m"), Some(&Some("uid-m".to_string())));

    let listing = vec![
        series_event("m", "\"1\""),
        instance("m", "20261012", "\"2\""),
        instance("m", "20261019", "\"1\""),
        instance("other", "20261012", "\"1\""),
    ];
    let (master, instances) = split_series(listing, "m");
    assert_eq!(master.unwrap().id.as_deref(), Some("m"));
    let ids: Vec<_> = instances.iter().map(|i| i.id.clone().unwrap()).collect();
    assert_eq!(ids, ["m_20261012", "m_20261019"]);
}

#[test]
fn a_series_changed_in_several_parts_is_read_once() {
    let plan = changes_plan(vec![
        series_event("m", "\"2\""),
        instance("m", "20261012", "\"2\""),
        instance("m", "20261019", "\"2\""),
    ]);

    assert!(plan.bodies.is_empty());
    assert_eq!(reread(&plan), ["m"]);
}

#[test]
fn a_cancelled_event_or_series_is_gone_unread() {
    let plan = changes_plan(vec![
        cancelled(event("lone", "\"2\"", None)),
        cancelled(series_event("m", "\"2\"")),
        cancelled(instance("m", "20261012", "\"2\"")),
    ]);

    assert!(plan.bodies.is_empty());
    assert_eq!(plan.vanished, ["lone", "m"]);
    assert!(plan.series.is_empty(), "a cancelled series is never read");
}

#[test]
fn a_cancelled_occurrence_moves_its_series() {
    let plan = changes_plan(vec![cancelled(instance("m", "20261019", "\"2\""))]);

    assert!(plan.vanished.is_empty());
    assert_eq!(reread(&plan), ["m"]);
}

/// A master carrying another `iCalUID` than its instances is not in their
/// listing: the series is then read by its id.
#[test]
fn a_series_whose_listing_lacks_its_master_reads_it_alone() {
    let listing = vec![
        instance("m", "20261012", "\"1\""),
        instance("m", "20261019", "\"1\""),
    ];

    let (master, instances) = split_series(listing, "m");

    assert!(master.is_none());
    assert_eq!(instances.len(), 2);
}

/// What Google answers a listing from `status`.
fn api_error(status: u16, reasons: &[&str]) -> GcalSendError {
    GcalSendError::Api(Box::new(GcalApiError {
        status,
        message: "refused".into(),
        reasons: reasons.iter().map(|reason| reason.to_string()).collect(),
        google_status: None,
        detail_reasons: Vec::new(),
        retry_after: None::<Duration>,
        method: "GET".into(),
    }))
}

/// A token Google expired (410) starts the calendar over in full; a
/// calendar deleted (410 `deleted`) or any other refusal fails the round.
#[test]
fn an_expired_token_starts_over() {
    assert!(token_listing(Err(api_error(410, &[]))).unwrap().is_none());

    let listed = token_listing(Ok((Vec::new(), Some("token-2".into())))).unwrap();
    assert_eq!(listed.unwrap().1.as_deref(), Some("token-2"));

    let err = token_listing(Err(api_error(410, &["deleted"]))).unwrap_err();
    assert_eq!(err.status, Some(410));
    let err = token_listing(Err(api_error(403, &[]))).unwrap_err();
    assert_eq!(err.status, Some(403));
}

const MONDAYS: [&str; 6] = [
    "2026-10-05",
    "2026-10-12",
    "2026-10-19",
    "2026-10-26",
    "2026-11-02",
    "2026-11-09",
];

/// The occurrence of the series `m` on `day` at `hour`, under
/// `summary`.
fn occurrence(day: &str, hour: &str, summary: &str) -> GcalEvent {
    let stamp = day.replace('-', "");
    from_value(json!({
        "id": format!("m_{stamp}T090000Z"),
        "etag": format!("\"{stamp}\""),
        "iCalUID": "uid-m",
        "recurringEventId": "m",
        "originalStartTime": {"dateTime": format!("{day}T09:00:00Z"), "timeZone": "UTC"},
        "summary": summary,
        "start": {"dateTime": format!("{day}T{hour}:00:00Z"), "timeZone": "UTC"},
        "end": {"dateTime": format!("{day}T{hour}:30:00Z"), "timeZone": "UTC"},
    }))
    .unwrap()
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

/// The weekly series, organized by `organizer`, with `attendees`.
fn meeting_master(organizer: &str, attendees: Value) -> GcalEvent {
    let mut master = to_value(weekly_master()).unwrap();
    master["organizer"] = json!({ "email": organizer });
    master["attendees"] = attendees;
    from_value(master).unwrap()
}

/// Every instance a window listing of the weekly series answers, as it
/// would be were none changed.
fn plain_window() -> Vec<GcalEvent> {
    MONDAYS
        .iter()
        .map(|day| occurrence(day, "09", "Series"))
        .collect()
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
/// with `instances`, as an update writes it: what it sends that
/// occurrence's instance, found among `instances` or in `window`.
fn one_occurrence(
    master: &GcalEvent,
    instances: &[GcalEvent],
    window: &[GcalEvent],
    staged: &str,
) -> OccurrenceAction {
    let base = entry(master.clone(), instances).ical;
    let changes = occurrence_changes(staged, &base).unwrap();
    assert_eq!(changes.len(), 1, "{changes:?}");
    let change = &changes[0];
    let instance =
        held_instance(master, instances, change).or_else(|| held_instance(master, window, change));
    occurrence_action("m", instance, change).unwrap()
}

/// An occurrence moved alone leaves the master as it is and replaces the
/// instance its window lists, merged onto it, on its own ETag.
#[test]
fn an_occurrence_moved_alone_replaces_its_instance_alone() {
    let master = weekly_master();
    let base = entry(master.clone(), &[]).ical;
    let staged = write(&base, &moved("2026-10-19", "10")).unwrap();

    assert!(master_write(&staged, &base, &master).unwrap().is_none());
    let OccurrenceAction::Replace {
        handle,
        event,
        etag,
    } = one_occurrence(&master, &[], &plain_window(), &staged)
    else {
        panic!("the instance is not replaced");
    };

    assert_eq!(handle, "m_20261019T090000Z");
    assert_eq!(etag.as_deref(), Some("\"20261019\""));
    let body = to_value(&event).unwrap();
    assert_eq!(body["start"]["dateTime"], "2026-10-19T10:00:00Z");
    assert_eq!(body["recurringEventId"], "m");
    assert_eq!(
        body["originalStartTime"]["dateTime"],
        "2026-10-19T09:00:00Z"
    );
    assert_eq!(body["summary"], "Series");
    assert!(body.get("recurrence").is_none(), "{body}");
}

#[test]
fn an_exception_reverted_is_replaced_back_with_the_series() {
    let master = weekly_master();
    let moved = occurrence("2026-10-12", "10", "Moved");
    let base = entry(master.clone(), slice::from_ref(&moved)).ical;
    let staged = master.to_ical();
    assert_ne!(staged, base);

    assert!(master_write(&staged, &base, &master).unwrap().is_none());
    let OccurrenceAction::Replace { handle, event, .. } =
        one_occurrence(&master, &[moved], &[], &staged)
    else {
        panic!("the exception is not replaced");
    };

    assert_eq!(handle, "m_20261012T090000Z");
    let body = to_value(&event).unwrap();
    assert_eq!(body["summary"], "Series");
    assert_eq!(body["start"]["dateTime"], "2026-10-12T09:00:00Z");
}

/// Removing an occurrence whose instance is cancelled already sends
/// nothing, nor does an object holding what Google holds.
#[test]
fn a_cancelled_instance_is_not_deleted_again() {
    let master = weekly_master();
    let gone = cancelled(occurrence("2026-10-12", "09", "Series"));
    let base = entry(master.clone(), slice::from_ref(&gone)).ical;

    assert!(occurrence_changes(&base, &base).unwrap().is_empty());
    assert!(master_write(&base, &base, &master).unwrap().is_none());

    let plain = entry(master.clone(), &[]).ical;
    let removed = remove(&plain, &this("2026-10-12", json!({})))
        .unwrap()
        .unwrap();
    let change = &occurrence_changes(&removed, &plain).unwrap()[0];
    assert_eq!(change.write, OccurrenceWrite::Delete);
    let action = occurrence_action("m", Some(gone), change).unwrap();
    assert!(matches!(action, OccurrenceAction::Nothing));
}

/// A removal whose occurrence has no instance is done already; an
/// override of no occurrence the series has is refused for good.
#[test]
fn an_occurrence_without_its_instance_is_gone_or_refused() {
    let master = weekly_master();
    let plain = entry(master.clone(), &[]).ical;
    let removed = remove(&plain, &this("2026-10-12", json!({})))
        .unwrap()
        .unwrap();
    let change = &occurrence_changes(&removed, &plain).unwrap()[0];
    assert!(matches!(
        occurrence_action("m", None, change).unwrap(),
        OccurrenceAction::Nothing
    ));

    let staged = write(&plain, &moved("2026-10-19", "10")).unwrap();
    let change = &occurrence_changes(&staged, &plain).unwrap()[0];
    let refused = occurrence_action("m", None, change)
        .err()
        .expect("an override of no instance");
    assert_eq!(refused.status, Some(REFUSED));
}

/// An occurrence write Google answered `status` and `message`, beside
/// one that landed, as the edit answers it.
fn refused_with(status: u16, message: &str) -> BridgeError {
    let failure = BridgeError {
        message: format!("Calendar API returned HTTP {status}: {message}"),
        status: Some(status),
        ..Default::default()
    };
    occurrence_failure("m", parts_failure(vec![failure]).unwrap())
}

/// A transient, throttled or moved occurrence leaves the edit staged.
#[test]
fn an_occurrence_google_fails_leaves_the_edit_staged() {
    assert_eq!(refused_with(503, "Backend Error").status, Some(412));
    assert_eq!(refused_with(403, "Rate Limit Exceeded").status, Some(412));
    assert_eq!(refused_with(412, "Precondition Failed").status, Some(412));
}

#[test]
fn an_occurrence_google_refuses_for_good_refuses_the_edit() {
    let refused = refused_with(400, "Invalid start time.");

    assert_eq!(refused.status, Some(REFUSED));
    assert!(refused.message.contains("for good"), "{}", refused.message);
    assert_eq!(refused_with(403, "Forbidden").status, Some(REFUSED));
}

/// Jane's addresses on her primary calendar.
fn jane() -> Vec<String> {
    addresses("jane@example.com", "jane@example.com")
}

/// A new event at lunch, with `people` among its lines.
fn lunch(people: &str) -> String {
    format!(
        "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//Android//EN\r\n\
         BEGIN:VEVENT\r\nUID:lunch\r\nDTSTAMP:20261009T080000Z\r\n\
         DTSTART:20261012T120000Z\r\nDTEND:20261012T130000Z\r\nSUMMARY:Lunch\r\n\
         {people}END:VEVENT\r\nEND:VCALENDAR\r\n"
    )
}

#[test]
fn a_new_meeting_is_inserted_with_its_guests_invited() {
    for people in [
        "ATTENDEE:mailto:ada@example.com\r\n",
        "ORGANIZER:mailto:Jane@Example.com\r\nATTENDEE:mailto:ada@example.com\r\n",
    ] {
        let plan = create_plan(&lunch(people), &jane()).unwrap();

        assert_eq!(plan.insert, Some(GcalSendUpdates::All), "{people}");
        assert!(!plan.overridden && plan.quiet.is_none());
        assert_eq!(
            plan.event.ical_uid.as_deref(),
            Some("lunch"),
            "the UID is kept"
        );
    }
}

/// A meeting inserted again after a lost answer, which Google refuses as a
/// duplicate (409, checked live 2026-11-06), is the live master already
/// filed under its `iCalUID`.
#[test]
fn a_meeting_inserted_twice_is_the_event_already_there() {
    let earlier = GcalEvent {
        ical_uid: Some("lunch".into()),
        ..event("earlier", "\"7\"", None)
    };
    let listing = vec![
        cancelled(event("cancelled", "\"3\"", None)),
        event("earlier_1", "\"1\"", Some("earlier")),
        earlier,
    ];

    let held = held_event(listing).unwrap();

    assert_eq!(held.id.as_deref(), Some("earlier"));
    assert!(held_event(Vec::new()).is_none());
}

#[test]
fn a_new_event_nobody_is_invited_to_is_imported() {
    for people in [
        "",
        "ORGANIZER:mailto:jane@example.com\r\n",
        "ORGANIZER:mailto:boss@example.com\r\nATTENDEE:mailto:jane@example.com\r\n",
    ] {
        let plan = create_plan(&lunch(people), &jane()).unwrap();

        assert_eq!(plan.insert, None, "{people}");
    }
}

/// Master, occurrence and delete writes of a meeting the user organizes
/// all have Google tell every guest; the delete keeps its ETag.
#[test]
fn every_write_of_a_meeting_the_user_organizes_tells_its_guests() {
    let ada = json!([{ "email": "ada@example.com", "responseStatus": "needsAction" }]);
    let master = meeting_master("jane@example.com", ada);
    let base = entry(master.clone(), &[]).ical;
    let all = GcalSendUpdates::All;

    let renamed = base.replace("SUMMARY:Series", "SUMMARY:Weekly");
    assert!(master_write(&renamed, &base, &master).unwrap().is_some());
    assert_eq!(notified(&[&renamed, &base], &jane()), all);

    let moved = write(&base, &moved("2026-10-19", "10")).unwrap();
    assert_eq!(notified(&[&moved, &base], &jane()), all);

    let removed = remove(&base, &this("2026-10-26", json!({})))
        .unwrap()
        .unwrap();
    assert_eq!(notified(&[&removed, &base], &jane()), all);

    assert_eq!(notified(&[&base], &jane()), all);
    assert_eq!(delete_etag(Some("\"1\""), &master), Some("\"1\""));
}

/// The guests taken off a meeting hear of it: the copy the edit
/// replaces had them.
#[test]
fn a_meeting_whose_guests_are_all_taken_off_still_tells_them() {
    let master = meeting_master("jane@example.com", json!([{ "email": "ada@example.com" }]));
    let base = entry(master.clone(), &[]).ical;
    let staged: String = base
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE"))
        .collect();

    let written = master_write(&staged, &base, &master).unwrap().unwrap();

    assert!(to_value(&written).unwrap().get("attendees").is_none());
    assert_eq!(notified(&[&staged, &base], &jane()), GcalSendUpdates::All);
}

/// An event created on a secondary calendar is organized by that
/// calendar, which is the user's as much as their address is.
#[test]
fn a_meeting_a_secondary_calendar_organizes_tells_its_guests() {
    let team = "team@group.calendar.google.com";
    let master = meeting_master(team, json!([{ "email": "ada@example.com" }]));
    let base = entry(master, &[]).ical;
    let staged = base.replace("SUMMARY:Series", "SUMMARY:Weekly");

    let addresses = addresses("jane@example.com", team);

    assert_eq!(
        notified(&[&staged, &base], &addresses),
        GcalSendUpdates::All
    );
    assert_eq!(notified(&[&staged, &base], &jane()), GcalSendUpdates::None);
}

#[test]
fn a_write_of_an_event_without_guests_tells_nobody() {
    let master = weekly_master();
    let base = entry(master.clone(), &[]).ical;
    let renamed = base.replace("SUMMARY:Series", "SUMMARY:Weekly");
    let moved = write(&base, &moved("2026-10-19", "10")).unwrap();

    assert_eq!(notified(&[&renamed, &base], &jane()), GcalSendUpdates::None);
    assert_eq!(notified(&[&moved, &base], &jane()), GcalSendUpdates::None);
    assert_eq!(notified(&[&base], &jane()), GcalSendUpdates::None);
    assert_eq!(
        delete_etag(None, &master),
        None,
        "an unguarded delete names no ETag"
    );
}

/// Answering someone else's invitation is the attendee's own reply,
/// which no `sendUpdates` stands for: nobody is told anything new.
#[test]
fn an_answer_to_someone_elses_invitation_tells_nobody() {
    let people = json!([
        { "email": "jane@example.com", "responseStatus": "needsAction" },
        { "email": "ada@example.com", "responseStatus": "accepted" },
    ]);
    let master = meeting_master("boss@example.com", people);
    let base = entry(master.clone(), &[]).ical;
    let staged = base.replace(
        "PARTSTAT=NEEDS-ACTION;ROLE=REQ-PARTICIPANT:mailto:jane@",
        "PARTSTAT=ACCEPTED;ROLE=REQ-PARTICIPANT:mailto:jane@",
    );
    assert_ne!(staged, base);

    let written = master_write(&staged, &base, &master).unwrap().unwrap();

    assert_eq!(
        to_value(&written).unwrap()["attendees"][0]["responseStatus"],
        "accepted"
    );
    assert_eq!(notified(&[&staged, &base], &jane()), GcalSendUpdates::None);
    assert_eq!(notified(&[&base], &jane()), GcalSendUpdates::None);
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

/// A series overriding an occurrence, which the user organizes, is
/// inserted quietly without its guests, its exclusions in its recurrence.
#[test]
fn a_new_series_is_filed_quietly_without_its_guests() {
    let plan = create_plan(&new_series("RECURRENCE-ID:20261019T090000Z"), &jane()).unwrap();

    assert!(plan.overridden);
    assert_eq!(plan.insert, Some(GcalSendUpdates::None));
    let body = to_value(&plan.event).unwrap();
    assert!(body.get("attendees").is_none(), "{body}");
    assert!(
        body["recurrence"][1]
            .as_str()
            .unwrap()
            .starts_with("EXDATE"),
        "{body}"
    );
    assert!(plan.quiet.is_some_and(|quiet| !quiet.contains("ATTENDEE")));
}

/// An override of this and future occurrences has no instance to carry
/// it: refused before anything is written.
#[test]
fn a_new_series_overriding_this_and_future_is_refused_unwritten() {
    let ical = new_series("RECURRENCE-ID;RANGE=THISANDFUTURE:20261019T090000Z");

    let refused = create_plan(&ical, &jane()).err().expect("a refused create");

    assert_eq!(refused.status, Some(REFUSED), "{}", refused.message);
}

/// A series created without all its occurrences, deleted again, answers
/// a refusal when an occurrence was refused for good, 412 otherwise.
#[test]
fn a_series_created_without_all_its_occurrences_says_why() {
    let refused = create_failure("jane@example.com", BridgeError::refusal("no instance"));
    let failed = create_failure(
        "jane@example.com",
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

/// A delete of an entry Google no longer holds, read gone (410, or 404) or
/// read as a cancelled master, is done: nothing is left to delete, and
/// a delete answered gone is done too.
#[test]
fn a_delete_of_an_entry_already_gone_is_done() {
    let gone = |status| BridgeError {
        message: "gone".into(),
        status: Some(status),
        ..Default::default()
    };

    assert!(delete_read(Err(gone(404))).unwrap().is_none());
    assert!(delete_read(Err(gone(410))).unwrap().is_none());
    assert!(
        delete_read(Ok((cancelled(weekly_master()), Vec::new())))
            .unwrap()
            .is_none()
    );
    assert!(
        delete_read(Ok((weekly_master(), Vec::new())))
            .unwrap()
            .is_some()
    );
    assert_eq!(delete_read(Err(gone(500))).unwrap_err().status, Some(500));

    assert!(deleted(Err(gone(410))).is_ok());
    assert!(deleted(Err(gone(404))).is_ok());
    assert_eq!(deleted(Err(gone(412))).unwrap_err().status, Some(412));
}
