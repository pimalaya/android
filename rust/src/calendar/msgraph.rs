//! # Microsoft Graph calendars
//!
//! The calendar verbs of the [`Msgraph`] backend: the user's calendars as
//! collections, their events as iCalendar through io-msgraph's `ical`
//! projection.
//!
//! Graph's event delta runs only over a time window, which an event
//! leaving would read as deleted. So each pass lists a calendar's lone
//! events and series masters in full, at the master's `changeKey`,
//! removals told by absence; a series reads with its range's exceptions.
//!
//! An entry is read by `$batch`, 20 requests a call: the events, then each
//! series' instances over each window, sparing a first sync hundreds of
//! requests. One the batch could not serve goes again alone, where the
//! transport rides out throttling; an event gone by then is left out.
//!
//! Graph has no conditional event write: the staged revision is checked
//! right before it, a moved event answering 412 as on CalDAV. A series is
//! written as its master, then each occurrence held otherwise as its
//! instance: patched, deleted, or patched back, Graph having no reset.

use core::{future::Future, pin::pin};
use std::collections::BTreeMap;

use io_free::{
    driver::{CoroutineState, Driver},
    io::Io,
};

use io_msgraph::v1::{
    rest::{
        batch::MsgraphBatchResponse,
        users::{
            calendars::{
                MsgraphCalendar,
                list::{
                    MsgraphCalendarListParams, MsgraphCalendarListResponse, msgraph_calendar_list,
                },
            },
            events::{
                MsgraphEvent, MsgraphEventType,
                delete::msgraph_event_delete,
                get::msgraph_event_get,
                ical::{MSGRAPH_EVENT_ICAL_SELECT, MSGRAPH_EVENT_STASH_EXPAND},
                instances::msgraph_event_instance_list,
                list::{MsgraphEventListParams, MsgraphEventListResponse, msgraph_event_list},
                update::msgraph_event_update,
            },
        },
    },
    send::{MsgraphRequest, MsgraphSendError, MsgraphSendOutput, msgraph_send},
};
use jiff::{Timestamp, ToSpan, civil::Date, tz::TimeZone};
use log::{debug, warn};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, to_value};
use sha2::{Digest, Sha256};
use url::Url;

use crate::{
    calendar::{
        Calendar, Event, EventRef,
        msgraph::write::{
            GraphAsk, GraphCall, GraphReply, graph_entry_update, graph_series_create,
        },
        occurrence::{
            OccurrenceChange, OccurrenceWrite, no_instance, occurrence_changes, occurrences,
            refuse_ranges, set_apart, unattended,
        },
    },
    client::{
        Host,
        msgraph::{IO, Msgraph, alone, batched, graph_url, parse_graph_url},
    },
    error::{BridgeError, REFUSED, chain},
    offline::default_role,
};

/// The `$select` of the enumeration: an event's identity, kind and
/// revision.
const LIST_SELECT: &str = "id,changeKey,type,seriesMasterId";

/// The page size asked for when listing events.
const PAGE_SIZE: u32 = 500;

/// How far either side of today a series is searched for exceptions.
const SERIES_YEARS: i16 = 5;

/// The longest window Graph lists a series' instances over.
const MAX_WINDOW_YEARS: i16 = 5;

impl<H: Host> Msgraph<'_, H> {
    /// Lists the user's calendars. Collection URLs are left empty: the
    /// caller composes them, only it knowing the account they belong to.
    pub fn list_calendars(&mut self) -> Result<Vec<Calendar>, BridgeError> {
        let auth = self.auth();
        let params = MsgraphCalendarListParams {
            top: Some(100),
            ..Default::default()
        };

        let coroutine = msgraph_calendar_list(IO, &auth, "me", &params);
        let mut page = self.run(coroutine)?;

        let mut calendars = Vec::new();
        loop {
            calendars.extend(page.value.into_iter().filter_map(graph_calendar));

            let Some(next) = page.next_link else {
                break;
            };
            let url = parse_graph_url(&next)?;
            page = self.run(msgraph_send::<_, MsgraphCalendarListResponse>(
                IO,
                MsgraphRequest::get(&auth, url),
            ))?;
        }

        Ok(calendars)
    }

    /// Enumerates a calendar's lone events and series masters, in full,
    /// each named by its Graph id at its `changeKey`.
    pub fn list_events(&mut self, calendar: &str) -> Result<Vec<EventRef>, BridgeError> {
        let auth = self.auth();
        let params = MsgraphEventListParams {
            top: Some(PAGE_SIZE),
            select: Some(LIST_SELECT),
            ..Default::default()
        };

        let coroutine = msgraph_event_list(IO, &auth, "me", Some(calendar), &params, None);
        let events = self.event_pages(coroutine)?;

        Ok(unique(events)?
            .into_iter()
            .filter(|event| !event.id.is_empty() && event.series_master_id.is_none())
            .map(|event| EventRef {
                id: event.id,
                etag: event.change_key,
            })
            .collect())
    }

    /// The iCalendar objects of the named events, each at its master's
    /// `changeKey`, read by `$batch` ([`Self::read_entries`]).
    pub fn read_events(&mut self, ids: &[&str]) -> Result<Vec<Event>, BridgeError> {
        let today = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();

        self.read_entries(ids, today)
    }

    /// Files an iCalendar object as an event, answering its id and revision.
    ///
    /// A `transactionId` ([`create_body`]) lands a resent create on the
    /// first's event, not a second inviting twice. Read back with its
    /// stash: one whose UID was lost (a second event elsewhere) is deleted.
    ///
    /// A series setting occurrences apart is created whole: the master
    /// without its attendees, each occurrence through its instance, then
    /// the attendees, Graph inviting them once. One not landing whole is
    /// deleted again, a refused occurrence answering [`REFUSED`], any other
    /// failure 412, the create staying staged. An override of this and
    /// future occurrences is refused before anything is written.
    pub fn create_event(&mut self, calendar: &str, ical: &str) -> Result<EventRef, BridgeError> {
        self.drive(graph_series_create(Io::new(), calendar, ical))
    }

    /// Files an iCalendar object's master as an event ([`Self::create_event`]).
    fn create_master(&mut self, calendar: &str, ical: &str) -> Result<EventRef, BridgeError> {
        let auth = self.auth();
        let event =
            MsgraphEvent::create_from_ical(ical.as_bytes()).map_err(|err| err.to_string())?;
        let uid = event.stashed_uid();

        let url = graph_url(&format!("me/calendars/{calendar}/events"))?;
        let request = MsgraphRequest::post_json(&auth, url, &create_body(&event, ical))
            .map_err(|err| chain(&err))?;
        let coroutine = msgraph_send::<_, MsgraphEvent>(IO, request);
        let created = self.run(coroutine)?;
        let stored = self.fetch_event(&created.id)?;

        if uid.is_some() && stored.stashed_uid() != uid {
            let coroutine = msgraph_event_delete(IO, &auth, "me", &created.id);
            if let Err(err) = self.run(coroutine) {
                warn!(
                    "cannot delete event {} that lost its UID: {err}",
                    created.id
                );
            }
            return Err(format!(
                "Graph did not keep the UID of the event created in {calendar}, so it would \
                 read back as another event"
            )
            .into());
        }

        Ok(EventRef {
            id: stored.id,
            etag: stored.change_key,
        })
    }

    /// Writes an entry from an iCalendar object: its master, and each
    /// occurrence the object holds otherwise than Graph
    /// ([`GraphEntry::update`]).
    pub fn update_event(
        &mut self,
        id: &str,
        ical: &str,
        if_match: Option<&str>,
    ) -> Result<Option<String>, BridgeError> {
        GraphEntry {
            msgraph: Msgraph {
                client: self.client,
                token: self.token,
            },
            id,
        }
        .update(ical, if_match)
    }

    /// Deletes an event, the whole series for a master, conditionally on
    /// `if_match`; one read or answered gone (404, 410) is deleted already.
    pub fn delete_event(&mut self, id: &str, if_match: Option<&str>) -> Result<(), BridgeError> {
        let auth = self.auth();
        if if_match.is_some() {
            let Some(current) = delete_read(id, self.fetch_event(id))? else {
                return Ok(());
            };
            check_revision(id, &current, if_match)?;
        }

        let coroutine = msgraph_event_delete(IO, &auth, "me", id);
        deleted(self.run(coroutine).map(drop))
    }

    /// Reads one event with everything the projection reads, its stash
    /// expanded.
    fn fetch_event(&mut self, id: &str) -> Result<MsgraphEvent, BridgeError> {
        let auth = self.auth();
        let select = Some(MSGRAPH_EVENT_ICAL_SELECT);
        let expand = Some(MSGRAPH_EVENT_STASH_EXPAND);
        let coroutine = msgraph_event_get(IO, &auth, "me", id, select, expand);

        self.run(coroutine)
    }

    /// Reads one entry: the event, and the exceptions of a series.
    fn fetch_series(&mut self, id: &str) -> Result<(MsgraphEvent, Vec<MsgraphEvent>), BridgeError> {
        let master = self.fetch_event(id)?;
        if master.event_type != Some(MsgraphEventType::SeriesMaster) {
            return Ok((master, Vec::new()));
        }

        let today = Timestamp::now().to_zoned_datetime(TimeZone::UTC).date();
        let Some(windows) = series_windows(&master, today) else {
            warn!("series {id} has no readable range, its exceptions are skipped");
            return Ok((master, Vec::new()));
        };
        let auth = self.auth();

        let params = MsgraphEventListParams {
            top: Some(PAGE_SIZE),
            // NOTE: an exception needs its originalStart for its
            // RECURRENCE-ID, which the default listing leaves out.
            select: Some(MSGRAPH_EVENT_ICAL_SELECT),
            ..Default::default()
        };

        let mut exceptions = Vec::new();
        for (start, end) in windows {
            let coroutine = msgraph_event_instance_list(IO, &auth, "me", id, &start, &end, &params);
            exceptions.extend(
                self.event_pages(coroutine)?
                    .into_iter()
                    .filter(|event| event.event_type == Some(MsgraphEventType::Exception)),
            );
        }

        Ok((master, unique(exceptions)?))
    }

    /// Every event of a listing, its paging links followed.
    fn event_pages(
        &mut self,
        coroutine: impl Future<
            Output = Result<MsgraphSendOutput<MsgraphEventListResponse>, MsgraphSendError>,
        >,
    ) -> Result<Vec<MsgraphEvent>, BridgeError> {
        let page = self.run(coroutine)?;
        pages(page, |next| self.event_page(next))
    }
}

/// The requests an entry read or write sends beside the `$batch` and the
/// event read: a page of a listing, a window of a series' instances, and
/// one event patched or deleted.
impl<H: Host> Msgraph<'_, H> {
    /// Lists the instances of a series between two instants, every page.
    fn instances(
        &mut self,
        id: &str,
        start: &str,
        end: &str,
    ) -> Result<Vec<MsgraphEvent>, BridgeError> {
        let params = MsgraphEventListParams {
            top: Some(PAGE_SIZE),
            // NOTE: an instance is told by its originalStart, which the
            // default listing leaves out.
            select: Some(MSGRAPH_EVENT_ICAL_SELECT),
            ..Default::default()
        };
        let auth = self.auth();
        let coroutine = msgraph_event_instance_list(IO, &auth, "me", id, start, end, &params);
        self.event_pages(coroutine)
    }

    /// Patches one event, answering it as patched.
    fn patch_event(&mut self, id: &str, patch: &MsgraphEvent) -> Result<MsgraphEvent, BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_event_update(IO, &auth, "me", id, patch);
        self.run(coroutine)
    }

    /// Deletes one event.
    fn remove_event(&mut self, id: &str) -> Result<(), BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_event_delete(IO, &auth, "me", id);
        self.run(coroutine)?;
        Ok(())
    }

    /// Reads one page of an event listing from its absolute URL.
    fn event_page(&mut self, url: &str) -> Result<MsgraphEventListResponse, BridgeError> {
        let url = parse_graph_url(url)?;
        let auth = self.auth();
        self.run(msgraph_send::<_, MsgraphEventListResponse>(
            IO,
            MsgraphRequest::get(&auth, url),
        ))
    }
}

/// One Graph entry as its writes address it: a series or a lone event.
pub struct GraphEntry<'w, H> {
    /// The Graph API the writes go through.
    pub msgraph: Msgraph<'w, H>,
    /// The id of the entry's master.
    pub id: &'w str,
}

impl<H: Host> GraphEntry<'_, H> {
    /// Writes the master, patched from the server copy, then each
    /// occurrence ([`graph_entry_update`]).
    pub fn update(
        &mut self,
        ical: &str,
        if_match: Option<&str>,
    ) -> Result<Option<String>, BridgeError> {
        let coroutine = graph_entry_update(Io::new(), self.id, ical, if_match);
        self.msgraph.drive(coroutine)
    }
}

/// The driver of the entry writes ([`GraphCall`]): each call they ask run
/// as one read or one request.
impl<H: Host> Msgraph<'_, H> {
    /// Drives an entry write to completion.
    fn drive<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, BridgeError>>,
    ) -> Result<T, BridgeError> {
        let coroutine = pin!(coroutine);
        let mut driver = Driver::<GraphCall, _>::new(coroutine);
        let mut reply = None;
        loop {
            match driver.resume(reply.take()) {
                CoroutineState::Complete(written) => return written,
                CoroutineState::Yielded(ask) => reply = Some(self.answer(ask)),
                CoroutineState::Peeking(_) | CoroutineState::PeekingOr(..) => {
                    return Err("Graph entry write peeked at no stream".into());
                }
            }
        }
    }

    /// Runs one call an entry write asks ([`GraphAsk`]).
    fn answer(&mut self, ask: GraphAsk) -> GraphReply {
        match ask {
            GraphAsk::CreateMaster { calendar, ical } => {
                GraphReply::Created(self.create_master(&calendar, &ical))
            }
            GraphAsk::Series(id) => GraphReply::Series(self.fetch_series(&id)),
            GraphAsk::Event(id) => GraphReply::Event(self.fetch_event(&id)),
            GraphAsk::Instances { id, start, end } => {
                GraphReply::Instances(self.instances(&id, &start, &end))
            }
            GraphAsk::Patch { id, patch } => GraphReply::Event(self.patch_event(&id, &patch)),
            GraphAsk::Remove(id) => GraphReply::Removed(self.remove_event(&id)),
        }
    }
}

/// An io-msgraph calendar as a [`Calendar`], [`None`] without id.
///
/// `isDefaultCalendar` makes it the account's default, and `canEdit`
/// false (a shared calendar read only, a holidays one) not writable.
fn graph_calendar(calendar: MsgraphCalendar) -> Option<Calendar> {
    if calendar.id.is_empty() {
        return None;
    }

    Some(Calendar {
        name: calendar
            .name
            .as_option()
            .cloned()
            .unwrap_or_else(|| calendar.id.clone()),
        id: calendar.id,
        url: String::new(),
        description: None,
        color: calendar.hex_color.filter(|color| !color.is_empty()),
        role: default_role(calendar.is_default_calendar == Some(true)),
        writable: calendar.can_edit != Some(false),
        vtodo: None,
    })
}

/// The body of an event create: the event, and a `transactionId` making
/// Graph answer a second create with the event the first made.
///
/// It is the object's digest, the same for every attempt of one create.
fn create_body(event: &MsgraphEvent, ical: &str) -> Value {
    let mut body = to_value(event).unwrap_or_else(|_| Value::Object(Map::new()));
    if let Value::Object(fields) = &mut body {
        let digest = Sha256::digest(ical.as_bytes());
        let id: String = digest[..16]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        fields.insert("transactionId".into(), Value::String(id));
    }
    body
}

/// The address one event is read at: the read [`msgraph_event_get`] sends.
fn event_url(id: &str) -> Result<Url, BridgeError> {
    let mut url = graph_url(&format!("me/events/{id}"))?;
    url.query_pairs_mut()
        .append_pair("$select", MSGRAPH_EVENT_ICAL_SELECT)
        .append_pair("$expand", MSGRAPH_EVENT_STASH_EXPAND);
    Ok(url)
}

/// The address of a series' instances over one window: the first page
/// [`msgraph_event_instance_list`] asks for.
fn instances_url(id: &str, start: &str, end: &str) -> Result<Url, BridgeError> {
    let mut url = graph_url(&format!("me/events/{id}/instances"))?;
    url.query_pairs_mut()
        .append_pair("startDateTime", start)
        .append_pair("endDateTime", end)
        .append_pair("$top", &PAGE_SIZE.to_string())
        // NOTE: an exception needs its originalStart for its
        // RECURRENCE-ID, which the default listing leaves out.
        .append_pair("$select", MSGRAPH_EVENT_ICAL_SELECT);
    Ok(url)
}

/// The entry read, every request riding a `$batch`.
impl<H: Host> Msgraph<'_, H> {
    /// Reads the named entries: each event, and each series' exceptions over
    /// its windows ([`series_windows`]), every request riding a `$batch`.
    ///
    /// A reply the batch could not serve is sent again alone. An event gone
    /// (404 on it or its instances) is left out; any other failure fails.
    fn read_entries(&mut self, ids: &[&str], today: Date) -> Result<Vec<Event>, BridgeError> {
        let urls = ids
            .iter()
            .map(|id| event_url(id))
            .collect::<Result<Vec<_>, _>>()?;

        let mut masters: Vec<Option<MsgraphEvent>> = Vec::with_capacity(ids.len());
        for (index, reply) in batched(|requests| self.batch(requests), &urls)?
            .into_iter()
            .enumerate()
        {
            let read = match batch_reply(reply) {
                BatchReply::Gone => None,
                BatchReply::Read(event) => Some(event),
                BatchReply::Alone => alone(self.fetch_event(ids[index]))?,
            };
            masters.push(read);
        }

        let jobs = jobs(ids, &masters, today)?;
        let urls: Vec<Url> = jobs.iter().map(|(_, url)| url.clone()).collect();
        let mut instances: Vec<Vec<MsgraphEvent>> = Vec::with_capacity(ids.len());
        instances.resize_with(ids.len(), Vec::new);
        let mut gone = vec![false; ids.len()];
        for ((index, url), reply) in jobs
            .iter()
            .zip(batched(|requests| self.batch(requests), &urls)?)
        {
            if gone[*index] {
                continue;
            }
            let page = match batch_reply(reply) {
                BatchReply::Gone => None,
                BatchReply::Read(page) => Some(page),
                BatchReply::Alone => alone(self.event_page(url.as_str()))?,
            };
            let Some(page) = page else {
                gone[*index] = true;
                continue;
            };
            instances[*index].extend(pages(page, |next| self.event_page(next))?);
        }

        entries(masters, instances, &gone)
    }
}

/// What one reply of a `$batch` read answers for.
enum BatchReply<T> {
    /// The resource is gone (404): left out.
    Gone,
    /// The resource, as the batch served it.
    Read(T),
    /// The batch could not serve it (a reply missing, failed or
    /// unreadable): sent again alone.
    Alone,
}

/// The reply of a `$batch` read for one resource, [`None`] when the batch
/// had none for it.
fn batch_reply<T: DeserializeOwned>(reply: Option<MsgraphBatchResponse>) -> BatchReply<T> {
    match reply {
        Some(reply) if reply.status == 404 => BatchReply::Gone,
        Some(reply) if (200..300).contains(&reply.status) => match reply.parse() {
            Ok(read) => BatchReply::Read(read),
            Err(_) => BatchReply::Alone,
        },
        _ => BatchReply::Alone,
    }
}

/// The instance listings an entry read sends: one per window of each
/// series `masters` read, by the index of its id in `ids`.
///
/// They keep window order, so the exceptions are gathered as the
/// one-by-one read ([`Msgraph::fetch_series`]) gathers them.
fn jobs(
    ids: &[&str],
    masters: &[Option<MsgraphEvent>],
    today: Date,
) -> Result<Vec<(usize, Url)>, BridgeError> {
    let mut jobs = Vec::new();
    for (index, master) in masters.iter().enumerate() {
        let Some(master) = master else { continue };
        if master.event_type != Some(MsgraphEventType::SeriesMaster) {
            continue;
        }
        let Some(windows) = series_windows(master, today) else {
            warn!(
                "series {} has no readable range, its exceptions are skipped",
                ids[index]
            );
            continue;
        };
        for (start, end) in windows {
            jobs.push((index, instances_url(ids[index], &start, &end)?));
        }
    }
    Ok(jobs)
}

/// Every event of a listing from its first `page`, each `nextLink` read
/// by `next` until none is left.
fn pages(
    mut page: MsgraphEventListResponse,
    mut next: impl FnMut(&str) -> Result<MsgraphEventListResponse, BridgeError>,
) -> Result<Vec<MsgraphEvent>, BridgeError> {
    let mut events = Vec::new();
    loop {
        events.extend(page.value);
        let Some(link) = page.next_link else {
            break;
        };
        page = next(&link)?;
    }
    Ok(events)
}

/// The entries an entry read built: each master read, with the instances
/// listed for it, but those gone (404) and the series `gone` marks.
fn entries(
    masters: Vec<Option<MsgraphEvent>>,
    instances: Vec<Vec<MsgraphEvent>>,
    gone: &[bool],
) -> Result<Vec<Event>, BridgeError> {
    let mut events = Vec::with_capacity(masters.len());
    for (index, (master, instances)) in masters.into_iter().zip(instances).enumerate() {
        let Some(master) = master else { continue };
        if gone[index] {
            continue;
        }
        events.push(entry(master, instances)?);
    }
    Ok(events)
}

/// One entry: its master at its `changeKey`, with the exceptions among
/// the `instances` of its windows, each once.
fn entry(master: MsgraphEvent, instances: Vec<MsgraphEvent>) -> Result<Event, BridgeError> {
    let exceptions = unique(
        instances
            .into_iter()
            .filter(|event| event.event_type == Some(MsgraphEventType::Exception))
            .collect(),
    )?;
    let exceptions: Vec<&MsgraphEvent> = exceptions.iter().collect();
    Ok(Event {
        ical: master.to_ical_series(&exceptions),
        id: master.id,
        etag: master.change_key,
        ical_base64: None,
    })
}

/// Drops the events a page boundary repeated, Graph overlapping
/// consecutive `nextLink` pages; one id read at two revisions is an
/// error.
fn unique(events: Vec<MsgraphEvent>) -> Result<Vec<MsgraphEvent>, BridgeError> {
    let mut seen = BTreeMap::new();
    let mut unique = Vec::with_capacity(events.len());

    for event in events {
        match seen.get(&event.id) {
            None => {
                seen.insert(event.id.clone(), event.change_key.clone());
                unique.push(event);
            }
            Some(change_key) if *change_key == event.change_key => {}
            Some(_) => {
                return Err(format!(
                    "Event {} listed twice at different revisions by Graph",
                    event.id
                )
                .into());
            }
        }
    }

    Ok(unique)
}

/// The windows a series' exceptions are read in, each at most five years.
///
/// Graph answers 400 past that. A series is read within [`SERIES_YEARS`] of
/// `today`, none if it ended before: a 1604 birthday (Outlook's yearless
/// year) or a 1601-to-9000 invitation would cost thousands of requests.
fn series_windows(master: &MsgraphEvent, today: Date) -> Option<Vec<(String, String)>> {
    let (start, end) = master.recurrence.as_option()?.bounds()?;
    let years = SERIES_YEARS.years();
    let floor = today.checked_sub(years).ok()?;
    let ceiling = today.checked_add(years).ok()?;
    let end = match end {
        Some(end) => end.min(ceiling).checked_add(1.day()).ok()?,
        None => ceiling,
    };
    let start = start.max(floor);

    let instant = |date: Date| -> Option<String> {
        let timestamp = date.to_zoned_datetime(TimeZone::UTC).ok()?.timestamp();
        Some(timestamp.strftime("%Y-%m-%dT%H:%M:%SZ").to_string())
    };

    let mut windows = Vec::new();
    let mut from = start;
    while from < end {
        let longest = from
            .checked_add(MAX_WINDOW_YEARS.years())
            .ok()?
            .checked_sub(1.day())
            .ok()?;
        let to = longest.min(end);
        windows.push((instant(from)?, instant(to)?));
        from = to;
    }

    Some(windows)
}

/// How a new object is created: alone, or `whole`, its occurrences set
/// apart written through their instances after it.
struct CreatePlan {
    /// Whether the object sets occurrences apart (overrides, exclusions).
    whole: bool,
    /// The object without its attendees, the master filed first, when
    /// whole.
    quiet: Option<String>,
}

/// How [`Msgraph::create_event`] files `ical`; an override of this and
/// future occurrences is refused ([`refuse_ranges`]).
fn create_plan(ical: &str) -> Result<CreatePlan, BridgeError> {
    refuse_ranges(ical, "Microsoft Graph")?;
    let (overridden, excluded) = set_apart(ical)?;
    let whole = overridden || excluded;
    let quiet = match whole {
        true => unattended(ical)?,
        false => None,
    };
    Ok(CreatePlan { whole, quiet })
}

/// What a series created in `calendar` without all its occurrences, and
/// deleted again, answers: [`REFUSED`] when an occurrence was refused for
/// good, 412 otherwise, the create staying staged.
fn create_failure(calendar: &str, err: BridgeError) -> BridgeError {
    let message = format!(
        "Graph took the series created in {calendar} without all its \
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

/// Whether Graph answered the event gone (404, 410).
fn gone(err: &BridgeError) -> bool {
    matches!(err.status, Some(404 | 410))
}

/// The revision read of a delete of `id`: [`None`] when the event is gone
/// already, nothing being left to delete.
fn delete_read(
    id: &str,
    read: Result<MsgraphEvent, BridgeError>,
) -> Result<Option<MsgraphEvent>, BridgeError> {
    match read {
        Err(err) if gone(&err) => {
            debug!("event {id} gone already");
            Ok(None)
        }
        read => read.map(Some),
    }
}

/// A delete answered gone is done.
fn deleted(answer: Result<(), BridgeError>) -> Result<(), BridgeError> {
    match answer {
        Err(err) if gone(&err) => Ok(()),
        answer => answer,
    }
}

/// What an entry write sends before its occurrences.
#[derive(Debug)]
struct EntryPlan {
    /// The master's patch, [`None`] when the master is as Graph holds it.
    patch: Option<MsgraphEvent>,
    /// Whether occurrences are held otherwise than Graph holds them.
    occurrences: bool,
}

/// What [`GraphEntry::update`] writes of `ical` over the series `current`
/// with its `exceptions`, once its revision checks against `if_match`.
///
/// The patch is what changed against that copy; an edit of occurrences
/// alone leaves the master as it is.
fn entry_plan(
    id: &str,
    ical: &str,
    current: &MsgraphEvent,
    exceptions: &[MsgraphEvent],
    if_match: Option<&str>,
) -> Result<EntryPlan, BridgeError> {
    check_revision(id, current, if_match)?;

    let held: Vec<&MsgraphEvent> = exceptions.iter().collect();
    let base = current.to_ical_series(&held);
    let patch = MsgraphEvent::update_from_ical(ical.as_bytes(), base.as_bytes())
        .map_err(|err| err.to_string())?;
    let pending = occurrence_changes(ical, &base)?;

    Ok(EntryPlan {
        patch: (patch != MsgraphEvent::default()).then_some(patch),
        occurrences: !pending.is_empty(),
    })
}

/// What an entry write of event `id` answers when an occurrence did not
/// land: [`REFUSED`] when refused for good, 412 otherwise, the edit
/// staying staged.
fn entry_failure(id: &str, err: BridgeError) -> BridgeError {
    match err.status {
        Some(REFUSED) => BridgeError::refusal(format!(
            "Graph refuses an occurrence of event {id} for good: {err}"
        )),
        _ => BridgeError {
            message: format!("Event {id} was written to Graph without all its occurrences: {err}"),
            status: Some(412),
            ..Default::default()
        },
    }
}

/// The instance among `instances` of the series `master` that stands for
/// the occurrence `change` writes, told by the identity its projection
/// gives it.
fn held_instance<'a>(
    master: &MsgraphEvent,
    instances: &'a [MsgraphEvent],
    change: &OccurrenceChange,
) -> Option<&'a MsgraphEvent> {
    instances.iter().find(|instance| {
        occurrences(&master.to_ical_series(&[instance]))
            .is_ok_and(|ids| ids.first() == Some(&change.id))
    })
}

/// One occurrence write, sent to the instance standing for it.
#[derive(Debug)]
enum InstanceWrite {
    /// The instance named is deleted.
    Delete(String),
    /// The instance named is patched.
    Patch(String, Box<MsgraphEvent>),
}

/// What writing `change` sends the `instance` of series `id` standing for
/// it, [`None`] when nothing.
///
/// An occurrence with no instance is gone already, which is all a removal
/// asks, or an override of no occurrence the series has, which Graph has
/// nowhere to keep ([`no_instance`]).
fn occurrence_write(
    id: &str,
    instance: Option<String>,
    change: &OccurrenceChange,
) -> Result<Option<InstanceWrite>, BridgeError> {
    let Some(instance) = instance else {
        return match change.write {
            OccurrenceWrite::Delete => Ok(None),
            OccurrenceWrite::Update { .. } => Err(no_instance("Graph", id, change)),
        };
    };

    match &change.write {
        OccurrenceWrite::Delete => Ok(Some(InstanceWrite::Delete(instance))),
        OccurrenceWrite::Update { staged, server } => {
            let patch =
                MsgraphEvent::instance_update_from_ical(staged.as_bytes(), server.as_bytes())
                    .map_err(|err| err.to_string())?;
            Ok(patch.map(|patch| InstanceWrite::Patch(instance, Box::new(patch))))
        }
    }
}

/// Refuses a write when the event moved on Graph since `if_match`, with
/// the status a CalDAV server answers a failed precondition with.
fn check_revision(
    id: &str,
    current: &MsgraphEvent,
    if_match: Option<&str>,
) -> Result<(), BridgeError> {
    match if_match {
        Some(expected) if current.change_key.as_deref() != Some(expected) => Err(BridgeError {
            message: format!("Event {id} changed on Graph since it was read"),
            status: Some(412),
            ..Default::default()
        }),
        _ => Ok(()),
    }
}

mod write;

#[cfg(test)]
mod tests;
