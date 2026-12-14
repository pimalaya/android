//! # Google calendars
//!
//! The [`Gcal`] backend: the user's calendar list as collections, their
//! events as iCalendar through io-gcal's `ical` projection.
//!
//! Google is instance-granular where the store is resource-granular: a
//! series is a master plus one event per changed or cancelled instance,
//! each with its own ETag. An entry's revision is the master's folded with
//! its instances', so an instance edit reads as the entry moving.
//!
//! A first round lists a calendar in full and keeps its last page's
//! `syncToken`; later ones list what changed since, same parameters. A
//! changed instance names its series, read again whole by `iCalUID`; a
//! token Google expired (410) starts the calendar over in full.
//!
//! Writes go to the master, `If-Match` on its ETag, once the folded
//! revision checks (a moved entry answers 412, as on CalDAV). Each
//! occurrence held otherwise then goes to its instance: replaced, deleted,
//! or replaced back with the series, Google having no reset of an exception.
//!
//! Google mails the guests only when a write names `sendUpdates`, so
//! every write names it: `all` when the user organizes the event with
//! attendees ([`organized`]), `none` otherwise. A create announced so is
//! an insert, an import inviting nobody.

use core::future::Future;
use std::{collections::BTreeMap, pin::pin};

use io_free::{
    driver::{CoroutineState, Driver},
    io::Io,
};
use io_gcal::v3::{
    rest::{
        acl::GcalAccessRole,
        calendar_list::{
            GcalCalendarListEntry,
            get::gcal_calendar_list_entry_get,
            list::{GcalCalendarListEntryListParams, gcal_calendar_list_entry_list},
        },
        events::{
            GcalEvent, GcalEventStatus, GcalEvents, GcalSendUpdates,
            delete::gcal_event_delete,
            get::gcal_event_get,
            import::{GcalEventImportParams, gcal_event_import},
            insert::{GcalEventInsertParams, gcal_event_insert},
            instances::{GcalEventInstanceListParams, gcal_event_instance_list},
            list::{GcalEventListParams, gcal_event_list},
            update::{GcalEventUpdateParams, gcal_event_update},
        },
    },
    send::{GCAL_API_BASE, GcalSendError},
};
use io_http::coroutine::Http;
use log::{debug, info};
use sha2::{Digest, Sha256};

use crate::{
    calendar::{
        Calendar, Event, EventDelta, EventRef, EventUpdate,
        gcal::write::{GcalAsk, GcalCall, GcalReply, gcal_entry_update, gcal_series_create},
        occurrence::{
            OccurrenceChange, OccurrenceWrite, no_instance, occurrences, refuse_ranges, set_apart,
            unattended,
        },
        read::organized,
    },
    client::{Auth, Client, Host, http::HttpWay},
    error::{BridgeError, REFUSED, coroutine_error},
    offline::default_role,
};

/// The vocabulary token of every Calendar coroutine.
const IO: Io<Http> = Io::new();

/// The page size asked for when listing events, the API's ceiling.
const PAGE_SIZE: u32 = 2500;

/// A Google account's Calendar API, signed in to with an OAuth 2.0 token.
pub struct Gcal<'c, H> {
    pub client: &'c mut Client<H>,
    pub token: &'c str,
}

impl<H: Host> Gcal<'_, H> {
    /// The primary calendar's id, the address of the account it belongs to,
    /// read off the calendar list, which older grants' list scope covers too.
    pub fn primary_id(&mut self) -> Result<Option<String>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_calendar_list_entry_get(IO, &auth, "primary");

        Ok(self.run(coroutine)?.id)
    }

    /// Lists the user's calendars. Collection URLs are left empty: the
    /// caller composes them, only it knowing the account they belong to.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let mut calendars = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let params = GcalCalendarListEntryListParams {
                page_token: page_token.as_deref(),
                ..Default::default()
            };
            let coroutine = gcal_calendar_list_entry_list(IO, &auth, &params);
            let page = self.run(coroutine)?;

            calendars.extend(page.items.into_iter().filter_map(gcal_calendar));

            match page.next_page_token {
                Some(next) => page_token = Some(next),
                None => return Ok(calendars),
            }
        }
    }

    /// One round of a calendar: all, or what changed since its `syncToken`.
    ///
    /// [`None`] once Google expired it (410). Bodies come whole: a series
    /// changed in any part is reread by `iCalUID` (changes carry what moved);
    /// a cancelled lone event or master is the entry gone.
    pub fn sync_events(
        &mut self,
        calendar: &str,
        cursor: Option<&str>,
    ) -> Result<Option<EventDelta>, BridgeError> {
        let Some(token) = cursor else {
            let (events, token) = self
                .listing(calendar, None, None)?
                .map_err(|err| coroutine_error(&err))?;
            let bodies: Vec<Event> = entries(events)
                .into_iter()
                .map(|(master, instances)| entry(master, &instances))
                .collect();
            return Ok(Some(delta(bodies, Vec::new(), token, true)));
        };

        let Some((changes, token)) = token_listing(self.listing(calendar, None, Some(token))?)?
        else {
            return Ok(None);
        };
        let ChangesPlan {
            mut bodies,
            mut vanished,
            series,
        } = changes_plan(changes);

        for (id, uid) in series {
            match self.series_by_uid(calendar, &id, uid.as_deref())? {
                Some((master, instances)) => bodies.push(entry(master, &instances)),
                None => vanished.push(id),
            }
        }

        Ok(Some(delta(bodies, vanished, token, false)))
    }

    /// The iCalendar objects of the named events, each at its folded
    /// revision.
    pub fn read_events(&mut self, calendar: &str, ids: &[&str]) -> Result<Vec<Event>, BridgeError> {
        let mut events = Vec::with_capacity(ids.len());

        for id in ids {
            let (master, instances) = self.series(calendar, id)?;
            let mut event = entry(master, &instances);
            event.id = id.to_string();
            events.push(event);
        }

        Ok(events)
    }

    /// Creates an event from an iCalendar object in a calendar, as
    /// [`Self::create_entry`] says, `address` the account's.
    pub fn create_event(
        &mut self,
        calendar: &str,
        ical: &str,
        address: &str,
    ) -> Result<EventRef, BridgeError> {
        self.create_entry(calendar, ical, &addresses(address, calendar))
    }

    /// Writes an entry from an iCalendar object: its master, and each
    /// occurrence the object holds otherwise than Google
    /// ([`GcalEntry::update`]).
    pub fn update_event(
        &mut self,
        calendar: &str,
        event: &EventUpdate,
    ) -> Result<Option<String>, BridgeError> {
        GcalEntry {
            gcal: Gcal {
                client: self.client,
                token: self.token,
            },
            calendar,
            id: event.id,
        }
        .update(event.ical, event.etag, &addresses(event.address, calendar))
    }

    /// Deletes an event, as [`GcalEntry::delete`] says, `address` the
    /// account's.
    pub fn delete_event(
        &mut self,
        calendar: &str,
        id: &str,
        if_match: Option<&str>,
        address: &str,
    ) -> Result<(), BridgeError> {
        GcalEntry {
            gcal: Gcal {
                client: self.client,
                token: self.token,
            },
            calendar,
            id,
        }
        .delete(if_match, &addresses(address, calendar))
    }

    /// Runs one Google Calendar coroutine to completion over the
    /// transport.
    fn run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, GcalSendError>>,
    ) -> Result<T, BridgeError> {
        self.try_run(coroutine)?
            .map_err(|err| coroutine_error(&err))
    }

    /// [`Self::run`] keeping Calendar's own error, so a caller can
    /// tell an expired sync token apart; the outer error is the
    /// transport's.
    fn try_run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, GcalSendError>>,
    ) -> Result<Result<T, GcalSendError>, BridgeError> {
        let coroutine = pin!(coroutine);
        self.client.http(HttpWay::fixed(GCAL_API_BASE), coroutine)
    }

    /// Drives an entry write of `calendar` ([`GcalCall`]) to completion,
    /// each call it asks one request.
    fn drive<T>(
        &mut self,
        calendar: &str,
        coroutine: impl Future<Output = Result<T, BridgeError>>,
    ) -> Result<T, BridgeError> {
        let coroutine = pin!(coroutine);
        let mut driver = Driver::<GcalCall, _>::new(coroutine);
        let mut reply = None;
        loop {
            match driver.resume(reply.take()) {
                CoroutineState::Complete(written) => return written,
                CoroutineState::Yielded(ask) => reply = Some(self.answer(calendar, ask)),
                CoroutineState::Peeking(_) | CoroutineState::PeekingOr(..) => {
                    return Err("Google entry write peeked at no stream".into());
                }
            }
        }
    }

    /// Runs one call an entry write of `calendar` asks ([`GcalAsk`]).
    fn answer(&mut self, calendar: &str, ask: GcalAsk) -> GcalReply {
        match ask {
            GcalAsk::Insert {
                event,
                send_updates,
            } => GcalReply::Event(self.insert(calendar, &event, send_updates)),
            GcalAsk::Held(event) => GcalReply::Held(self.held(calendar, &event)),
            GcalAsk::Import(event) => GcalReply::Event(self.import(calendar, &event)),
            GcalAsk::Series(id) => GcalReply::Series(self.series(calendar, &id)),
            GcalAsk::Event(id) => GcalReply::Event(self.event(calendar, &id)),
            GcalAsk::Instances { id, start, end } => {
                GcalReply::Instances(self.instances(calendar, &id, &start, &end))
            }
            GcalAsk::Update {
                id,
                event,
                etag,
                send_updates,
            } => {
                GcalReply::Event(self.update(calendar, &id, &event, etag.as_deref(), send_updates))
            }
            GcalAsk::Delete {
                id,
                etag,
                send_updates,
            } => GcalReply::Deleted(self.delete(calendar, &id, etag.as_deref(), send_updates)),
        }
    }
}

/// The requests a calendar read sends: a page of `events.list`, and one
/// event.
impl<H: Host> Gcal<'_, H> {
    /// Lists one page of a calendar's events; Calendar's own error is
    /// kept, so an expired sync token can be told apart.
    fn events(
        &mut self,
        calendar: &str,
        params: &GcalEventListParams,
    ) -> Result<Result<GcalEvents, GcalSendError>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_list(IO, &auth, calendar, params);
        self.try_run(coroutine)
    }

    /// Reads one event.
    fn event(&mut self, calendar: &str, id: &str) -> Result<GcalEvent, BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_get(IO, &auth, calendar, id, None, None);
        self.run(coroutine)
    }
}

/// The requests an entry write sends beside its reads, each on its ETag
/// and naming who Google notifies where the request has the option.
impl<H: Host> Gcal<'_, H> {
    /// Imports one event, which notifies nobody.
    fn import(&mut self, calendar: &str, event: &GcalEvent) -> Result<GcalEvent, BridgeError> {
        let params = GcalEventImportParams::default();
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_import(IO, &auth, calendar, event, &params);
        self.run(coroutine)
    }

    /// Inserts one event.
    fn insert(
        &mut self,
        calendar: &str,
        event: &GcalEvent,
        send_updates: GcalSendUpdates,
    ) -> Result<GcalEvent, BridgeError> {
        let params = GcalEventInsertParams {
            send_updates: Some(send_updates),
            ..Default::default()
        };
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_insert(IO, &auth, calendar, event, &params);
        self.run(coroutine)
    }

    /// Lists the instances of a series starting between two instants, at
    /// most one page: a window of days holds fewer than a page.
    fn instances(
        &mut self,
        calendar: &str,
        id: &str,
        start: &str,
        end: &str,
    ) -> Result<Vec<GcalEvent>, BridgeError> {
        let params = GcalEventInstanceListParams {
            time_min: Some(start),
            time_max: Some(end),
            max_results: Some(PAGE_SIZE),
            ..Default::default()
        };
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_instance_list(IO, &auth, calendar, id, &params);
        Ok(self.run(coroutine)?.items)
    }

    /// Replaces one event, answering it as replaced.
    fn update(
        &mut self,
        calendar: &str,
        id: &str,
        event: &GcalEvent,
        if_match: Option<&str>,
        send_updates: GcalSendUpdates,
    ) -> Result<GcalEvent, BridgeError> {
        let params = GcalEventUpdateParams {
            send_updates: Some(send_updates),
            ..Default::default()
        };
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_update(IO, &auth, calendar, id, event, &params, if_match);
        self.run(coroutine)
    }

    /// Deletes one event.
    fn delete(
        &mut self,
        calendar: &str,
        id: &str,
        if_match: Option<&str>,
        send_updates: GcalSendUpdates,
    ) -> Result<(), BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine = gcal_event_delete(IO, &auth, calendar, id, Some(send_updates), if_match);
        self.run(coroutine)?;
        Ok(())
    }

    /// Files an iCalendar object as an event, answering its id and revision.
    ///
    /// An event the user organizes with attendees is inserted, notifying
    /// every guest, under the object's `iCalUID` (taken in place of an
    /// `id`). Any other is imported, which has no `sendUpdates`.
    ///
    /// A series overriding occurrences is created whole: inserted without
    /// its guests telling nobody, each override written through its
    /// instance, then the guests added to the master, Google inviting them
    /// once. One not landing whole is deleted again, a refused occurrence
    /// answering [`REFUSED`], any other failure 412, the create staying
    /// staged. An override of this and future occurrences is refused before
    /// anything is written. Its `EXDATE`s ride in the master's recurrence.
    fn create_entry(
        &mut self,
        calendar: &str,
        ical: &str,
        addresses: &[String],
    ) -> Result<EventRef, BridgeError> {
        let coroutine = gcal_series_create(Io::new(), calendar, ical, addresses);
        self.drive(calendar, coroutine)
    }

    /// The live event already filed under `event`'s `iCalUID`, if any.
    fn held(&mut self, calendar: &str, event: &GcalEvent) -> Option<GcalEvent> {
        let uid = event.ical_uid.as_deref()?;
        let (events, _) = self.listing(calendar, Some(uid), None).ok()?.ok()?;
        held_event(events)
    }
}

/// What a round from a sync token makes of the changes it lists.
struct ChangesPlan {
    /// The lone events changed, whole as listed.
    bodies: Vec<Event>,
    /// The lone events and masters cancelled.
    vanished: Vec<String>,
    /// The series to read again, by master id, with the `iCalUID` the
    /// changes named them by.
    series: BTreeMap<String, Option<String>>,
}

/// Sorts a round's changes: a lone event comes whole, a cancelled lone
/// event or master is gone, and a series changed in any part, an instance
/// cancelled included, is read again once, unless cancelled whole.
fn changes_plan(changes: Vec<GcalEvent>) -> ChangesPlan {
    let mut bodies = Vec::new();
    let mut vanished = Vec::new();
    let mut series: BTreeMap<String, Option<String>> = BTreeMap::new();

    for event in changes {
        if let Some(master) = event.recurring_event_id.clone() {
            let uid = series.entry(master).or_default();
            if uid.is_none() {
                *uid = event.ical_uid;
            }
            continue;
        }
        let Some(id) = event.id.clone().filter(|id| !id.is_empty()) else {
            continue;
        };
        if event.status == Some(GcalEventStatus::Cancelled) {
            vanished.push(id);
        } else if !event.recurrence.is_empty() {
            series.insert(id, event.ical_uid);
        } else {
            bodies.push(entry(event, &[]));
        }
    }

    series.retain(|id, _| !vanished.contains(id));
    ChangesPlan {
        bodies,
        vanished,
        series,
    }
}

/// A listing from a sync token: [`None`] once Google expired the token,
/// the calendar then listed in full.
fn token_listing(listed: Result<Listed, GcalSendError>) -> Result<Option<Listed>, BridgeError> {
    match listed {
        Ok(listed) => Ok(Some(listed)),
        Err(err) if err.is_sync_token_expired() => {
            info!("calendar sync token expired, listing in full");
            Ok(None)
        }
        Err(err) => Err(coroutine_error(&err)),
    }
}

/// How a new event is filed.
struct CreatePlan {
    /// Whether the series overrides occurrences, written after it.
    overridden: bool,
    /// The series without its guests, filed first when they are invited
    /// last.
    quiet: Option<String>,
    /// The event filed.
    event: GcalEvent,
    /// Who an insert notifies; an import when [`None`].
    insert: Option<GcalSendUpdates>,
}

/// How `ical` is filed: inserted when the user organizes it with
/// attendees, quietly and without its guests when it also overrides
/// occurrences, imported otherwise. An override of this and future
/// occurrences is refused.
fn create_plan(ical: &str, addresses: &[String]) -> Result<CreatePlan, BridgeError> {
    refuse_ranges(ical, "Google Calendar")?;
    let (overridden, _) = set_apart(ical)?;
    let organizes = organized(ical, addresses);
    let quiet = match overridden && organizes {
        true => unattended(ical)?,
        false => None,
    };
    let master = quiet.as_deref().unwrap_or(ical);

    let event = GcalEvent::from_ical(master.as_bytes()).map_err(|err| err.to_string())?;
    let insert = organizes.then_some(match quiet {
        Some(_) => GcalSendUpdates::None,
        None => GcalSendUpdates::All,
    });
    Ok(CreatePlan {
        overridden,
        quiet,
        event,
        insert,
    })
}

/// The live event among those filed under one `iCalUID`: its master, not
/// cancelled.
fn held_event(events: Vec<GcalEvent>) -> Option<GcalEvent> {
    events.into_iter().find(|held| {
        held.recurring_event_id.is_none() && held.status != Some(GcalEventStatus::Cancelled)
    })
}

/// What a series created in `calendar` without all its occurrences, and
/// deleted again, answers: a refusal of an occurrence for good, 412
/// otherwise.
fn create_failure(calendar: &str, err: BridgeError) -> BridgeError {
    let message = format!(
        "Google took the series created in {calendar} without all its \
         occurrences, so it was deleted again: {err}"
    );
    match err.status {
        Some(REFUSED) => BridgeError::refusal(message),
        _ => BridgeError {
            message,
            status: Some(412),
            ..Default::default()
        },
    }
}

/// Who Google notifies of a write: every guest when the user organizes
/// one of the objects it concerns with attendees ([`organized`]), nobody
/// otherwise.
fn notified(objects: &[&str], addresses: &[String]) -> GcalSendUpdates {
    match objects.iter().any(|ical| organized(ical, addresses)) {
        true => GcalSendUpdates::All,
        false => GcalSendUpdates::None,
    }
}

/// The addresses the user organizes a Google calendar's events under:
/// the account's, and the calendar's own id, which is the organizer of
/// an event created on a calendar other than the primary one.
fn addresses(address: &str, calendar: &str) -> Vec<String> {
    [address, calendar]
        .into_iter()
        .filter(|address| !address.is_empty())
        .map(str::to_string)
        .collect()
}

/// One Google entry as its writes address it: a series in a calendar.
pub struct GcalEntry<'w, H> {
    /// The Calendar API the writes go through.
    pub gcal: Gcal<'w, H>,
    /// The calendar holding the entry.
    pub calendar: &'w str,
    /// The id of the entry's master.
    pub id: &'w str,
}

impl<H: Host> GcalEntry<'_, H> {
    /// Deletes the entry, the whole series for a master, on `if_match`.
    ///
    /// Read first either way: the guests hear of the deletion when the
    /// user organizes the copy it removes. An entry read gone (404, 410) or
    /// as a cancelled master, or whose delete is answered gone, is deleted
    /// already: the removal is done, whatever its revision.
    pub fn delete(
        &mut self,
        if_match: Option<&str>,
        addresses: &[String],
    ) -> Result<(), BridgeError> {
        let read = self.gcal.series(self.calendar, self.id);
        let Some((current, instances)) = delete_read(read)? else {
            debug!(
                "event {} of {} gone or cancelled already",
                self.id, self.calendar
            );
            return Ok(());
        };
        check_revision(self.id, &current, &instances, if_match)?;

        let held = entry(current.clone(), &instances).ical;
        let etag = delete_etag(if_match, &current);
        deleted(
            self.gcal
                .delete(self.calendar, self.id, etag, notified(&[&held], addresses)),
        )
    }

    /// Writes the master, merged onto the server copy, then each
    /// occurrence ([`gcal_entry_update`]).
    pub fn update(
        &mut self,
        ical: &str,
        if_match: Option<&str>,
        addresses: &[String],
    ) -> Result<Option<String>, BridgeError> {
        let coroutine = gcal_entry_update(Io::new(), self.id, ical, if_match, addresses);
        self.gcal.drive(self.calendar, coroutine)
    }
}

/// What a read of an entry to delete leaves to delete: [`None`] when it
/// is gone (404, 410) or its master cancelled, the removal done already.
fn delete_read(
    read: Result<(GcalEvent, Vec<GcalEvent>), BridgeError>,
) -> Result<Option<(GcalEvent, Vec<GcalEvent>)>, BridgeError> {
    match read {
        Err(err) if matches!(err.status, Some(404 | 410)) => Ok(None),
        read => {
            Ok(read.map(|(current, instances)| {
                standing(current).map(|current| (current, instances))
            })?)
        }
    }
}

/// The ETag a delete goes on: the master's, when the delete is guarded.
fn delete_etag<'a>(if_match: Option<&str>, current: &'a GcalEvent) -> Option<&'a str> {
    if_match.and(current.etag.as_deref())
}

/// A delete answered gone (404, 410) deleted already.
fn deleted(deleted: Result<(), BridgeError>) -> Result<(), BridgeError> {
    match deleted {
        Err(err) if matches!(err.status, Some(404 | 410)) => Ok(()),
        deleted => deleted,
    }
}

/// The master `ical` writes over the server copy `current`, whose own
/// iCalendar is `base`: [`None`] when the edit leaves it as it is (an edit
/// of occurrences alone), else merged onto `current`, which keeps what the
/// projection does not model.
fn master_write(
    ical: &str,
    base: &str,
    current: &GcalEvent,
) -> Result<Option<GcalEvent>, BridgeError> {
    let projected = GcalEvent::from_ical(ical.as_bytes()).map_err(|err| err.to_string())?;
    let held = GcalEvent::from_ical(base.as_bytes()).map_err(|err| err.to_string())?;
    Ok((projected != held).then(|| projected.merge(current)))
}

/// What an occurrence of the event `id` that did not land answers: a
/// refusal for good alone refuses the edit, anything else keeps it staged
/// (412).
fn occurrence_failure(id: &str, err: BridgeError) -> BridgeError {
    match err.status {
        Some(REFUSED) => BridgeError::refusal(format!(
            "Google refuses an occurrence of event {id} for good: {err}"
        )),
        _ => BridgeError {
            message: format!("Event {id} was written to Google without all its occurrences: {err}"),
            status: Some(412),
            ..Default::default()
        },
    }
}

/// The instance among `instances` of the occurrence `change` names, told
/// by the identity its projection with `master` gives it.
fn held_instance(
    master: &GcalEvent,
    instances: &[GcalEvent],
    change: &OccurrenceChange,
) -> Option<GcalEvent> {
    instances
        .iter()
        .find(|instance| {
            occurrences(&master.to_ical_series(&[instance]))
                .is_ok_and(|ids| ids.first() == Some(&change.id))
        })
        .cloned()
}

/// What one occurrence write sends to its instance.
enum OccurrenceAction {
    /// Nothing: the occurrence holds as staged already.
    Nothing,
    /// A delete of the instance `handle`, on its ETag.
    Delete {
        handle: String,
        etag: Option<String>,
    },
    /// A replacement of the instance `handle`, on its ETag.
    Replace {
        handle: String,
        event: Box<GcalEvent>,
        etag: Option<String>,
    },
}

/// What the occurrence `change` of the series `id` sends to its
/// `instance`: a removal deletes it unless cancelled already, an update
/// replaces it, merged onto it, unless it holds as staged.
///
/// An occurrence with no instance is gone already, which is all a removal
/// asks, or an override of no occurrence the series has, which Google has
/// nowhere to keep.
fn occurrence_action(
    id: &str,
    instance: Option<GcalEvent>,
    change: &OccurrenceChange,
) -> Result<OccurrenceAction, BridgeError> {
    let Some(instance) = instance.filter(|instance| instance.id.is_some()) else {
        return match change.write {
            OccurrenceWrite::Delete => Ok(OccurrenceAction::Nothing),
            OccurrenceWrite::Update { .. } => Err(no_instance("Google", id, change)),
        };
    };
    let handle = instance.id.clone().unwrap_or_default();
    let etag = instance.etag.clone();

    match &change.write {
        OccurrenceWrite::Delete if instance.status == Some(GcalEventStatus::Cancelled) => {
            Ok(OccurrenceAction::Nothing)
        }
        OccurrenceWrite::Delete => Ok(OccurrenceAction::Delete { handle, etag }),
        OccurrenceWrite::Update { staged, server } => {
            let projected =
                GcalEvent::from_ical(staged.as_bytes()).map_err(|err| err.to_string())?;
            let held = GcalEvent::from_ical(server.as_bytes()).map_err(|err| err.to_string())?;
            if projected == held {
                return Ok(OccurrenceAction::Nothing);
            }
            Ok(OccurrenceAction::Replace {
                handle,
                event: Box::new(projected.merge(&instance)),
                etag,
            })
        }
    }
}

/// A round's delta: every body it read, named at its revision.
fn delta(
    bodies: Vec<Event>,
    vanished: Vec<String>,
    token: Option<String>,
    complete: bool,
) -> EventDelta {
    EventDelta {
        changed: bodies
            .iter()
            .map(|event| EventRef {
                id: event.id.clone(),
                etag: event.etag.clone(),
            })
            .collect(),
        bodies,
        vanished,
        token,
        complete,
    }
}

/// A listing's events, and the `syncToken` its last page issued.
type Listed = (Vec<GcalEvent>, Option<String>);

/// The reads an entry is built from: a listing followed to its end, and
/// one series read whole.
impl<H: Host> Gcal<'_, H> {
    /// Every event of a calendar or one `iCalUID`, and its last `syncToken`.
    ///
    /// Pages followed, cancelled ones included: that is how Google removes an
    /// occurrence. The parameters never change but for the token, which Google
    /// answers only to the listing shape that issued it.
    fn listing(
        &mut self,
        calendar: &str,
        uid: Option<&str>,
        sync_token: Option<&str>,
    ) -> Result<Result<Listed, GcalSendError>, BridgeError> {
        let mut events = Vec::new();
        let mut page_token: Option<String> = None;

        loop {
            let params = GcalEventListParams {
                ical_uid: uid,
                max_results: Some(PAGE_SIZE),
                page_token: page_token.as_deref(),
                show_deleted: true,
                sync_token,
                ..Default::default()
            };
            let page = match self.events(calendar, &params)? {
                Ok(page) => page,
                Err(err) => return Ok(Err(err)),
            };
            events.extend(page.items);

            match page.next_page_token {
                Some(next) => page_token = Some(next),
                None => return Ok(Ok((events, page.next_sync_token))),
            }
        }
    }

    /// Reads one entry: the event, and the changed or cancelled instances
    /// of a series, which share its `iCalUID`.
    fn series(
        &mut self,
        calendar: &str,
        id: &str,
    ) -> Result<(GcalEvent, Vec<GcalEvent>), BridgeError> {
        let master = self.event(calendar, id)?;
        if master.recurrence.is_empty() {
            return Ok((master, Vec::new()));
        }
        let Some(uid) = master.ical_uid.clone() else {
            return Ok((master, Vec::new()));
        };

        let instances = self
            .listing(calendar, Some(&uid), None)?
            .map_err(|err| coroutine_error(&err))?
            .0
            .into_iter()
            .filter(|event| event.recurring_event_id.as_deref() == Some(id))
            .collect();

        Ok((master, instances))
    }

    /// Reads one changed series again, whole, by its `iCalUID` listing (the
    /// master and every instance at once); [`None`] when it is gone.
    ///
    /// Without an `iCalUID`, or when the listing leaves the master out, it
    /// is read as a fetch reads it: the master, then its instances.
    fn series_by_uid(
        &mut self,
        calendar: &str,
        id: &str,
        uid: Option<&str>,
    ) -> Result<Option<(GcalEvent, Vec<GcalEvent>)>, BridgeError> {
        if let Some(uid) = uid {
            let (events, _) = self
                .listing(calendar, Some(uid), None)?
                .map_err(|err| coroutine_error(&err))?;
            let (master, instances) = split_series(events, id);
            if let Some(master) = master {
                return Ok(standing(master).map(|master| (master, instances)));
            }
        }

        match self.series(calendar, id) {
            Ok((master, instances)) => Ok(standing(master).map(|master| (master, instances))),
            Err(err) if matches!(err.status, Some(404 | 410)) => Ok(None),
            Err(err) => Err(err),
        }
    }
}

/// A listing by one `iCalUID` split into the master `id`, when it holds
/// it, and the instances that belong to it.
fn split_series(events: Vec<GcalEvent>, id: &str) -> (Option<GcalEvent>, Vec<GcalEvent>) {
    let mut master = None;
    let mut instances = Vec::new();
    for event in events {
        if event.id.as_deref() == Some(id) {
            master = Some(event);
        } else if event.recurring_event_id.as_deref() == Some(id) {
            instances.push(event);
        }
    }
    (master, instances)
}

/// The event, unless it was cancelled.
fn standing(event: GcalEvent) -> Option<GcalEvent> {
    (event.status != Some(GcalEventStatus::Cancelled)).then_some(event)
}

/// A full listing grouped into entries: each lone event or series master
/// still standing, with the instances that belong to it.
fn entries(events: Vec<GcalEvent>) -> Vec<(GcalEvent, Vec<GcalEvent>)> {
    let mut masters = BTreeMap::new();
    let mut instances: BTreeMap<String, Vec<GcalEvent>> = BTreeMap::new();

    for event in events {
        match event.recurring_event_id.clone() {
            Some(master) => instances.entry(master).or_default().push(event),
            None => {
                let Some(id) = event.id.clone().filter(|id| !id.is_empty()) else {
                    continue;
                };
                if event.status == Some(GcalEventStatus::Cancelled) {
                    continue;
                }
                masters.insert(id, event);
            }
        }
    }

    masters
        .into_iter()
        .map(|(id, master)| (master, instances.remove(&id).unwrap_or_default()))
        .collect()
}

/// One entry as the store keeps it: the master and its instances as one
/// iCalendar object, at the folded revision.
fn entry(master: GcalEvent, instances: &[GcalEvent]) -> Event {
    let overrides: Vec<&GcalEvent> = instances.iter().collect();
    Event {
        etag: revision(&master, instances),
        ical: master.to_ical_series(&overrides),
        ical_base64: None,
        id: master.id.unwrap_or_default(),
    }
}

/// An entry's revision: the master's ETag alone, or folded with its
/// instances' when the series has any.
fn revision(master: &GcalEvent, instances: &[GcalEvent]) -> Option<String> {
    let etag = master.etag.clone()?;
    if instances.is_empty() {
        return Some(etag);
    }

    let mut etags: Vec<&str> = instances
        .iter()
        .filter_map(|instance| instance.etag.as_deref())
        .collect();
    etags.sort_unstable();

    let mut digest = Sha256::new();
    for instance in etags {
        digest.update(instance.as_bytes());
        digest.update(b"\n");
    }
    let hex: String = digest
        .finalize()
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();

    Some(format!("{etag}+{hex}"))
}

/// Refuses a write when the entry moved on Google since `if_match`, with
/// the status a CalDAV server answers a failed precondition with.
fn check_revision(
    id: &str,
    master: &GcalEvent,
    instances: &[GcalEvent],
    if_match: Option<&str>,
) -> Result<(), BridgeError> {
    match if_match {
        Some(expected) if revision(master, instances).as_deref() != Some(expected) => {
            Err(BridgeError {
                message: format!("Event {id} changed on Google since it was read"),
                status: Some(412),
                ..Default::default()
            })
        }
        _ => Ok(()),
    }
}

/// An io-gcal calendar list entry as a [`Calendar`], [`None`] without id.
///
/// The primary calendar is the account's default; one the user only reads
/// (`reader`, `freeBusyReader`) is not writable.
fn gcal_calendar(entry: GcalCalendarListEntry) -> Option<Calendar> {
    let id = entry.id.filter(|id| !id.is_empty())?;
    let writable = !matches!(
        entry.access_role,
        Some(GcalAccessRole::None | GcalAccessRole::FreeBusyReader | GcalAccessRole::Reader)
    );

    Some(Calendar {
        name: entry
            .summary_override
            .or(entry.summary)
            .unwrap_or_else(|| id.clone()),
        id,
        url: String::new(),
        description: entry.description,
        color: entry.background_color.filter(|color| !color.is_empty()),
        role: default_role(entry.primary == Some(true)),
        writable,
        vtodo: None,
    })
}

mod write;

#[cfg(test)]
mod tests;
