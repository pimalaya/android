//! # JMAP calendar tests
//!
//! The [`Jmap`] calendar verbs' own decisions over hand-built JMAP
//! values: the listing's events, the JSCalendar conversion both ways, and
//! the writes with their state guards, refusals and scheduling. Paging is
//! [`paged`]'s, tested in client/jmap.rs.
//!
//! [`Jmap`]: crate::client::jmap::Jmap
//! [`paged`]: crate::client::jmap::paged

use std::collections::BTreeMap;

use io_jmap::{
    calendars::calendar_event::{
        JmapCalendarEvent,
        set::{JmapCalendarEventSetArgs, JmapCalendarEventSetError, JmapCalendarEventSetOutput},
    },
    rfc8620::{error::JmapMethodError, session::JmapSession, set::JmapSetError},
};
use serde_json::{Value, from_value, json, to_value};

use crate::{
    calendar::{edit::write, jmap::*, series::remove},
    contact::jmap::jmap_addressbook,
    error::REFUSED,
};

/// A JMAP session naming `primary` accounts and `capabilities`.
fn jmap_session(capabilities: Value, primary: Value) -> JmapSession {
    from_value(json!({
        "username": "jane@example.com",
        "accounts": {},
        "primaryAccounts": primary,
        "capabilities": capabilities,
        "apiUrl": "https://api.example.com/jmap/",
        "downloadUrl": "",
        "uploadUrl": "",
        "eventSourceUrl": "",
        "state": "s1",
    }))
    .unwrap()
}

/// `isDefault` names the default; a calendar or a book shared read
/// only takes nothing, and rights the server left unsaid say nothing.
#[test]
fn the_default_is_the_one_jmap_names() {
    let session = jmap_session(json!({}), json!({ "urn:ietf:params:jmap:mail": "u42" }));
    let calendar = |value| jmap_calendar(&session, from_value(value).unwrap());
    let book = |value| jmap_addressbook(&session, from_value(value).unwrap());
    let may_write = |value| writable_calendar(&from_value(value).unwrap());

    let default = calendar(json!({
        "id": "c1", "isDefault": true,
        "myRights": { "mayReadItems": true, "mayWriteAll": true },
    }));
    let shared = calendar(json!({ "id": "c2", "myRights": { "mayReadItems": true } }));

    assert_eq!(default.role, "default");
    assert!(default.writable);
    assert!(!shared.writable);
    assert!(may_write(
        json!({ "mayReadItems": true, "mayWriteAll": true })
    ));
    assert!(!may_write(json!({ "mayReadItems": true })));
    assert!(may_write(json!({})));

    let rights = |write| json!({ "mayRead": true, "mayWrite": write, "mayShare": false, "mayDelete": false });
    let default = book(json!({ "id": "b1", "isDefault": true, "myRights": rights(true) }));
    let shared = book(json!({ "id": "b2", "myRights": rights(false) }));

    assert_eq!(default.role, "default");
    assert!(default.writable);
    assert_eq!(shared.role, "");
    assert!(!shared.writable);
}

/// One JSCalendar event the converter reads.
fn event(index: usize) -> Value {
    json!({
        "id": format!("e{index:04}"),
        "@type": "Event",
        "uid": format!("u{index}"),
        "title": format!("Event {index}"),
        "start": "2026-10-01T09:00:00",
        "duration": "PT1H",
    })
}

/// A weekly series on a JMAP calendar as a JSCalendar 2.0 server holds
/// it, with an attendee, and a member the conversion carries only through
/// its escape hatch.
fn standup() -> Value {
    json!({
        "id": "ev1",
        "calendarIds": { "c1": true },
        "@type": "Event",
        "uid": "standup",
        "title": "Standup",
        "start": "2026-10-01T09:00:00",
        "timeZone": "Europe/Paris",
        "duration": "PT30M",
        "recurrenceRule": { "@type": "RecurrenceRule", "frequency": "weekly" },
        "organizerCalendarAddress": "mailto:jane@example.com",
        "participants": {
            "p1": {
                "@type": "Participant",
                "name": "Ada",
                "calendarAddress": "mailto:ada@example.com",
                "roles": { "attendee": true },
            },
        },
        "useDefaultAlerts": true,
    })
}

/// The event `value` as the server holds it.
fn held(value: Value) -> JmapCalendarEvent {
    from_value(value).unwrap()
}

/// The iCalendar the listing gives an event, which is what an edit starts
/// from.
fn listed(value: Value) -> Event {
    jmap_event(held(value)).unwrap()
}

/// A new entry as the entry page starts it.
const NEW_ENTRY: &str = "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//Pimalaya//Android//EN\r\n\
    BEGIN:VEVENT\r\nUID:lunch\r\nDTSTAMP:20261009T080000Z\r\n\
    DTSTART;TZID=Europe/Paris:20261012T120000\r\nDURATION:PT1H\r\nSUMMARY:Lunch\r\n\
    END:VEVENT\r\nEND:VCALENDAR\r\n";

/// Jane's address, which organizes [`standup`].
fn jane() -> Vec<String> {
    vec!["jane@example.com".to_string()]
}

/// The JSON of the one event a create sends.
fn created(args: &JmapCalendarEventSetArgs) -> Value {
    to_value(args).unwrap()["create"]["e0"].take()
}

/// The JSON of the one patch an update sends.
fn patch(update: Update) -> Value {
    match update {
        Update::Write(args) => {
            let update = args.update.unwrap();
            assert_eq!(update.len(), 1, "{update:?}");
            to_value(update.into_values().next().unwrap()).unwrap()
        }
        Update::Unchanged(_) => panic!("an edit wrote nothing"),
    }
}

/// The `CalendarEvent/set` an update sends.
fn written(update: Update) -> JmapCalendarEventSetArgs {
    match update {
        Update::Write(args) => args,
        Update::Unchanged(_) => panic!("an edit wrote nothing"),
    }
}

/// A `CalendarEvent/set` answer refusing `refused` under its key or id.
fn answer(refused: &[(&str, Value)]) -> JmapCalendarEventSetOutput {
    let refusals: BTreeMap<_, _> = refused
        .iter()
        .map(|(key, err)| (key.to_string(), from_value(err.clone()).unwrap()))
        .collect();
    JmapCalendarEventSetOutput {
        new_state: "s2".into(),
        created: BTreeMap::new(),
        updated: BTreeMap::new(),
        destroyed: Vec::new(),
        not_created: refusals.clone(),
        not_updated: refusals.clone(),
        not_destroyed: refusals,
    }
}

/// A page read twice by a server ignoring its position, or an event listed
/// on two pages, is one event; each is read as iCalendar.
#[test]
fn a_server_ignoring_the_position_ends_the_listing_incomplete() {
    let page: Vec<JmapCalendarEvent> = (0..3).map(|index| held(event(index))).collect();
    let twice = page.iter().chain(&page).cloned().collect();

    let events = named_events(twice).unwrap();

    assert_eq!(events.len(), 3, "the repeated page is read once");
    assert!(events[0].ical.contains("UID:u0"), "{}", events[0].ical);
}

#[test]
fn a_new_entry_lands_in_its_calendar_under_the_id_the_server_gives() {
    let args = create_args("c1", NEW_ENTRY, &[]).unwrap();

    let sent = created(&args);
    assert_eq!(sent["calendarIds"], json!({ "c1": true }));
    assert_eq!(sent["uid"], "lunch");
    assert_eq!(sent["title"], "Lunch");
    assert_eq!(sent["start"], "2026-10-12T12:00:00");
    assert_eq!(sent["timeZone"], "Europe/Paris");
    assert!(sent.get("isOrigin").is_none(), "{sent}");
    assert!(sent.get("id").is_none(), "{sent}");

    let mut out = answer(&[]);
    out.created
        .insert("e0".into(), held(json!({ "id": "ev1" })));
    assert_eq!(created_id(&out).unwrap(), "ev1");

    out.created.clear();
    assert!(created_id(&out).is_err(), "a create naming no id");
}

#[test]
fn an_edit_patches_only_what_it_changed() {
    let before = listed(standup());
    let edited = before.ical.replace("SUMMARY:Standup", "SUMMARY:Daily");

    let update = update_plan(
        "ev1",
        Some(held(standup())),
        "s1".into(),
        &edited,
        before.etag.as_deref(),
        &[],
    )
    .unwrap();

    let args = written(update);
    assert_eq!(args.if_in_state.as_deref(), Some("s1"));
    let patch = to_value(args.update.unwrap()["ev1"].clone()).unwrap();
    assert_eq!(
        patch,
        json!({ "title": "Daily" }),
        "the escape hatch's member is never sent"
    );
}

#[test]
fn an_edit_changing_nothing_writes_nothing() {
    let before = listed(standup());

    let update = update_plan(
        "ev1",
        Some(held(standup())),
        "s1".into(),
        &before.ical,
        before.etag.as_deref(),
        &[],
    )
    .unwrap();

    match update {
        Update::Unchanged(revision) => assert_eq!(revision, before.etag),
        Update::Write(args) => panic!("an unchanged edit wrote {args:?}"),
    }
}

/// An edit or a delete staged against an event that moved or went since
/// its revision answers 412 before any set.
#[test]
fn an_edit_of_an_event_that_moved_is_never_written() {
    let before = listed(standup());
    let mut renamed = standup();
    renamed["title"] = Value::from("Renamed elsewhere");
    let edited = before.ical.replace("SUMMARY:Standup", "SUMMARY:Daily");
    let plan = |current| {
        update_plan(
            "ev1",
            current,
            "s1".into(),
            &edited,
            before.etag.as_deref(),
            &[],
        )
    };

    let err = plan(Some(held(renamed))).err().expect("a moved event");
    assert_eq!(err.status, Some(412));

    let err = plan(None).err().expect("a gone event");
    assert_eq!(err.status, Some(412));
}

/// A `CalendarEvent/set` refused for its `ifInState`, as a write racing
/// another client meets, answers 412: nothing landed.
#[test]
fn a_set_refused_for_its_state_waits() {
    let err =
        JmapCalendarEventSetError::Set(JmapSetError::Method(JmapMethodError::StateMismatch {
            description: None,
        }));

    assert_eq!(set_failure(&err).status, Some(412));
}

#[test]
fn a_property_the_server_refuses_is_refused_for_good() {
    let out = answer(&[(
        "ev1",
        json!({ "type": "invalidProperties", "properties": ["recurrenceOverrides"] }),
    )]);

    let err = item_failure(
        "The server refused the event change",
        &out.not_updated["ev1"],
    );

    assert_eq!(err.status, Some(REFUSED));
    assert!(
        err.message.contains("recurrenceOverrides"),
        "{}",
        err.message
    );
}

#[test]
fn a_rate_limited_create_waits() {
    let out = answer(&[("e0", json!({ "type": "rateLimit" }))]);

    let err = created_id(&out).expect_err("a refused create");

    assert_eq!(err.status, Some(412));
}

#[test]
fn a_delete_goes_under_the_state_its_check_read() {
    let before = listed(standup());

    let args = destroy_args(
        "ev1",
        Some(held(standup())),
        "s1".into(),
        before.etag.as_deref(),
        &[],
    )
    .unwrap()
    .expect("a destroy");

    assert_eq!(args.if_in_state.as_deref(), Some("s1"));
    assert_eq!(args.destroy, Some(vec!["ev1".to_string()]));

    let unguarded = destroy_args("ev1", Some(held(standup())), "s1".into(), None, &[])
        .unwrap()
        .expect("a destroy");
    assert_eq!(unguarded.if_in_state, None);
}

/// A delete of an event read as gone sends nothing, and one the server no
/// longer finds at destroy time converges too.
#[test]
fn a_delete_of_an_event_already_gone_converges() {
    let before = listed(standup());

    let guarded = destroy_args("ev1", None, "s1".into(), before.etag.as_deref(), &[]).unwrap();
    let unguarded = destroy_args("ev1", None, "s1".into(), None, &[]).unwrap();

    assert!(guarded.is_none(), "a delete of an event gone sends nothing");
    assert!(unguarded.is_none());
    assert!(destroyed(&answer(&[("ev1", json!({ "type": "notFound" }))]), "ev1").is_ok());
    assert!(destroyed(&answer(&[]), "ev1").is_ok());

    let err = destroyed(&answer(&[("ev1", json!({ "type": "forbidden" }))]), "ev1")
        .expect_err("a refused destroy");
    assert_eq!(err.status, Some(REFUSED));
}

#[test]
fn a_delete_of_an_event_that_moved_is_never_sent() {
    let before = listed(standup());
    let mut renamed = standup();
    renamed["title"] = Value::from("Renamed elsewhere");

    let err = destroy_args(
        "ev1",
        Some(held(renamed)),
        "s1".into(),
        before.etag.as_deref(),
        &[],
    )
    .expect_err("a moved event");

    assert_eq!(err.status, Some(412));
}

#[test]
fn a_series_reads_as_a_series_with_its_people() {
    let listed = listed(standup());

    assert!(
        listed.ical.contains("RRULE:FREQ=WEEKLY\r\n"),
        "{}",
        listed.ical
    );
    assert!(
        listed.ical.contains("mailto:ada@example.com"),
        "{}",
        listed.ical
    );
    assert!(listed.ical.contains("ORGANIZER"), "{}", listed.ical);
    assert!(
        !listed.ical.contains("JSPTR=recurrenceRule"),
        "{}",
        listed.ical
    );
}

#[test]
fn a_new_series_is_written_as_jscalendar_2_0() {
    let series = NEW_ENTRY
        .replace("VERSION:2.0\r\n", "VERSION:2.0\r\nMETHOD:REQUEST\r\n")
        .replace(
            "SUMMARY:Lunch\r\n",
            "SUMMARY:Lunch\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\n\
             ORGANIZER:mailto:jane@example.com\r\nATTENDEE;CN=Ada:mailto:ada@example.com\r\n",
        );

    let sent = created(&create_args("c1", &series, &[]).unwrap());

    assert_eq!(sent["version"], "2.0", "{sent}");
    assert!(sent.get("method").is_none(), "{sent}");
    assert_eq!(sent["recurrenceRule"]["frequency"], "weekly", "{sent}");
    assert_eq!(sent["recurrenceRule"]["count"], 4, "{sent}");
    assert!(sent.get("recurrenceRules").is_none(), "{sent}");
    assert_eq!(sent["organizerCalendarAddress"], "mailto:jane@example.com");
    assert!(sent.get("replyTo").is_none(), "{sent}");
    let ada = sent["participants"]
        .as_object()
        .unwrap()
        .values()
        .find(|participant| participant["name"] == "Ada")
        .expect("the attendee");
    assert_eq!(ada["calendarAddress"], "mailto:ada@example.com", "{sent}");
    assert!(ada.get("sendTo").is_none(), "{sent}");
}

/// JSCalendar 2.0 holds one rule, and a second would ride a hatch
/// Stalwart 0.16 drops: the series is refused before any set, created or
/// edited.
#[test]
fn a_series_of_two_rules_is_refused_for_good() {
    let rules = "SUMMARY:Lunch\r\nRRULE:FREQ=WEEKLY\r\nRRULE:FREQ=MONTHLY\r\n";
    let series = NEW_ENTRY.replace("SUMMARY:Lunch\r\n", rules);

    let err = create_args("c1", &series, &[]).expect_err("a refused create");

    assert_eq!(err.status, Some(REFUSED));
    assert!(
        err.message.contains("one recurrence rule"),
        "{}",
        err.message
    );

    let before = listed(standup());
    let edited = before.ical.replace(
        "RRULE:FREQ=WEEKLY\r\n",
        "RRULE:FREQ=WEEKLY\r\nRRULE:FREQ=MONTHLY\r\n",
    );
    assert_ne!(edited, before.ical);

    let err = update_plan(
        "ev1",
        Some(held(standup())),
        "s1".into(),
        &edited,
        before.etag.as_deref(),
        &[],
    )
    .err()
    .expect("a refused edit");

    assert_eq!(err.status, Some(REFUSED));
}

#[test]
fn every_write_of_a_meeting_the_user_organizes_is_scheduled() {
    let series = NEW_ENTRY.replace(
        "SUMMARY:Lunch\r\n",
        "SUMMARY:Lunch\r\nRRULE:FREQ=WEEKLY;COUNT=4\r\nATTENDEE;CN=Ada:mailto:ada@example.com\r\n",
    );
    let create = create_args("c1", &series, &jane()).unwrap();
    assert!(
        create.send_scheduling_messages,
        "a meeting with no organizer is the user's"
    );

    let before = listed(standup());
    let update = |ical: &str| {
        update_plan(
            "ev1",
            Some(held(standup())),
            "s1".into(),
            ical,
            before.etag.as_deref(),
            &jane(),
        )
        .unwrap()
    };
    let edited = before.ical.replace("SUMMARY:Standup", "SUMMARY:Daily");
    assert!(written(update(&edited)).send_scheduling_messages);

    let edit = json!({
        "scope": "this",
        "recurrenceId": "20261008T090000",
        "start": {"time": "20261008T100000"},
    });
    let moved = write(&before.ical, &edit.to_string()).unwrap();
    let patched = patch(update(&moved));
    assert_eq!(
        patched.as_object().unwrap().keys().collect::<Vec<_>>(),
        ["recurrenceOverrides"]
    );
    assert!(written(update(&moved)).send_scheduling_messages);

    let edit = json!({"scope": "this", "recurrenceId": "20261015T090000"});
    let left = remove(&before.ical, &edit.to_string()).unwrap().unwrap();
    assert!(written(update(&left)).send_scheduling_messages);

    let destroy = destroy_args(
        "ev1",
        Some(held(standup())),
        "s1".into(),
        before.etag.as_deref(),
        &jane(),
    )
    .unwrap()
    .expect("a destroy");
    assert!(destroy.send_scheduling_messages);
}

/// The attendees taken off a meeting are cancelled: the copy the edit
/// replaces had them.
#[test]
fn a_meeting_whose_attendees_are_all_taken_off_is_scheduled() {
    let before = listed(standup());
    let alone: String = before
        .ical
        .split_inclusive("\r\n")
        .filter(|line| !line.starts_with("ATTENDEE"))
        .collect();
    assert_ne!(alone, before.ical);

    let update = update_plan(
        "ev1",
        Some(held(standup())),
        "s1".into(),
        &alone,
        before.etag.as_deref(),
        &jane(),
    )
    .unwrap();

    assert!(written(update).send_scheduling_messages);
}

#[test]
fn a_write_of_an_event_without_attendees_is_not_scheduled() {
    let lunch = NEW_ENTRY.replace(
        "SUMMARY:Lunch\r\n",
        "SUMMARY:Lunch\r\nORGANIZER:mailto:jane@example.com\r\n",
    );
    let create = create_args("c1", &lunch, &jane()).unwrap();
    assert!(!create.send_scheduling_messages);

    let mut stored = created(&create);
    stored["id"] = Value::from("ev1");
    let before = listed(stored.clone());
    let edited = before.ical.replace("SUMMARY:Lunch", "SUMMARY:Brunch");
    let update = update_plan(
        "ev1",
        Some(held(stored.clone())),
        "s1".into(),
        &edited,
        before.etag.as_deref(),
        &jane(),
    )
    .unwrap();
    assert!(!written(update).send_scheduling_messages);

    let destroy = destroy_args("ev1", Some(held(stored)), "s1".into(), None, &jane())
        .unwrap()
        .expect("a destroy");
    assert!(!destroy.send_scheduling_messages);
}

/// Answering someone else's invitation would send the organizer an iTIP
/// `REPLY` under `sendSchedulingMessages`, a reply flow the app does not
/// drive: nothing new is sent.
#[test]
fn an_answer_to_someone_elses_invitation_is_not_scheduled() {
    let mut invitation = standup();
    invitation["organizerCalendarAddress"] = json!("mailto:boss@example.com");
    invitation["participants"]["p2"] = json!({
        "@type": "Participant",
        "calendarAddress": "mailto:jane@example.com",
        "roles": { "attendee": true },
        "participationStatus": "needs-action",
    });
    let before = listed(invitation.clone());
    let answered = before
        .ical
        .replace("PARTSTAT=NEEDS-ACTION", "PARTSTAT=ACCEPTED");
    assert_ne!(answered, before.ical);

    let update = update_plan(
        "ev1",
        Some(held(invitation.clone())),
        "s1".into(),
        &answered,
        before.etag.as_deref(),
        &jane(),
    )
    .unwrap();
    assert!(!written(update).send_scheduling_messages);

    let destroy = destroy_args(
        "ev1",
        Some(held(invitation)),
        "s1".into(),
        before.etag.as_deref(),
        &jane(),
    )
    .unwrap()
    .expect("a destroy");
    assert!(!destroy.send_scheduling_messages);
}
