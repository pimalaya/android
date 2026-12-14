//! # Google entry writes
//!
//! The writes of a Google entry whose order matters, as app-owned
//! coroutines: a series created whole and undone when it does not land
//! ([`gcal_series_create`]), and a master written before the occurrences
//! it holds otherwise ([`gcal_entry_update`]).
//!
//! The order of the calls and what each answer decides are the app's;
//! each call is one request of the Calendar API ([`GcalCall`]), which
//! [`Gcal`](crate::calendar::gcal::Gcal) runs as one run of the transport.

use core::convert::identity;

use io_free::{io::Io, vocab::Request};
use io_gcal::v3::rest::events::{GcalEvent, GcalSendUpdates};
use log::warn;

use crate::{
    calendar::{
        EventRef,
        gcal::{
            CreatePlan, OccurrenceAction, check_revision, create_failure, create_plan, deleted,
            entry, held_instance, master_write, notified, occurrence_action, occurrence_failure,
            revision,
        },
        occurrence::{OccurrenceChange, occurrence_changes, occurrence_window, refuse_ranges},
    },
    error::{BridgeError, parts_failure},
};

/// The calls a Google entry write asks of its calendar, each answered by
/// one request.
pub struct GcalCall;

impl Request for GcalCall {
    type Params = GcalAsk;
    type Output<'a> = GcalReply;
}

/// One call an entry write asks of its calendar.
#[derive(Debug)]
pub enum GcalAsk {
    /// `events.insert`, notifying as `send_updates` says.
    Insert {
        event: Box<GcalEvent>,
        send_updates: GcalSendUpdates,
    },
    /// The live event already filed under the event's `iCalUID`.
    Held(Box<GcalEvent>),
    /// `events.import`, which notifies nobody.
    Import(Box<GcalEvent>),
    /// The event `id` and the changed or cancelled instances of its
    /// series.
    Series(String),
    /// `events.get` of the event `id`.
    Event(String),
    /// `events.instances` of the series `id` starting in `[start, end)`.
    Instances {
        id: String,
        start: String,
        end: String,
    },
    /// `events.update` of the event `id` on `etag`.
    Update {
        id: String,
        event: Box<GcalEvent>,
        etag: Option<String>,
        send_updates: GcalSendUpdates,
    },
    /// `events.delete` of the event `id` on `etag`.
    Delete {
        id: String,
        etag: Option<String>,
        send_updates: GcalSendUpdates,
    },
}

/// The answer of one [`GcalAsk`].
pub enum GcalReply {
    /// The event an insert, an import, a get or an update answers.
    Event(Result<GcalEvent, BridgeError>),
    /// The event [`GcalAsk::Held`] found, if any.
    Held(Option<GcalEvent>),
    /// A series and its instances.
    Series(Result<(GcalEvent, Vec<GcalEvent>), BridgeError>),
    /// The instances of a window.
    Instances(Result<Vec<GcalEvent>, BridgeError>),
    /// A delete.
    Deleted(Result<(), BridgeError>),
}

/// Files `ical` as an event in `calendar`, answering its id and revision,
/// as [`create_plan`] says: inserted or imported, then for a series
/// overriding occurrences each override written through its instance and,
/// when its guests were left out, the guests added last, Google inviting
/// them once. A series not landing whole is deleted again
/// ([`create_failure`]).
pub async fn gcal_series_create(
    io: Io<GcalCall>,
    calendar: &str,
    ical: &str,
    addresses: &[String],
) -> Result<EventRef, BridgeError> {
    let CreatePlan {
        overridden,
        quiet,
        event,
        insert,
    } = create_plan(ical, addresses)?;
    let master = quiet.as_deref().unwrap_or(ical);

    let created = match insert {
        Some(send_updates) => {
            let ask = GcalAsk::Insert {
                event: Box::new(event.clone()),
                send_updates,
            };
            match event_call(io, ask).await {
                Err(err) if err.status == Some(409) => {
                    let GcalReply::Held(held) = call(io, GcalAsk::Held(Box::new(event))).await
                    else {
                        return Err(out_of_step());
                    };
                    held.ok_or(err)?
                }
                inserted => inserted?,
            }
        }
        None => event_call(io, GcalAsk::Import(Box::new(event))).await?,
    };
    let id = created.id.clone().unwrap_or_default();
    if !overridden {
        return Ok(EventRef {
            etag: revision(&created, &[]),
            id,
        });
    }

    let mut told = GcalSendUpdates::None;
    let written = match write_occurrences(io, &id, master, None, GcalSendUpdates::None).await {
        Ok(written) => match &quiet {
            Some(_) => {
                told = GcalSendUpdates::All;
                invite(io, &id, ical).await
            }
            None => Ok(written),
        },
        Err(err) => Err(err),
    };
    match written {
        Ok(etag) => Ok(EventRef { etag, id }),
        Err(err) => {
            let undo = GcalAsk::Delete {
                id: id.clone(),
                etag: None,
                send_updates: told,
            };
            if let Err(undo) = delete_call(io, undo).await {
                warn!("cannot delete series {id} of {calendar} again: {undo}");
            }
            Err(create_failure(calendar, err))
        }
    }
}

/// Writes the entry `id` from `ical` on `if_match`: the master, merged
/// onto the server copy, then each occurrence.
///
/// The merge keeps what the projection does not model. An occurrence not
/// landing answers 412 once the rest is written, the edit staying staged;
/// refused for good alone, a refusal not a wait ([`occurrence_failure`]).
pub async fn gcal_entry_update(
    io: Io<GcalCall>,
    id: &str,
    ical: &str,
    if_match: Option<&str>,
    addresses: &[String],
) -> Result<Option<String>, BridgeError> {
    refuse_ranges(ical, "Google Calendar")?;
    let (current, instances) = series_call(io, id).await?;
    check_revision(id, &current, &instances, if_match)?;

    let base = entry(current.clone(), &instances).ical;
    let send_updates = notified(&[ical, &base], addresses);
    let pending = occurrence_changes(ical, &base)?;
    let master = master_write(ical, &base, &current)?;

    let wrote = master.is_some();
    let mut written = revision(&current, &instances);
    if let Some(event) = master {
        let ask = GcalAsk::Update {
            id: id.to_string(),
            event: Box::new(event),
            etag: current.etag.clone(),
            send_updates,
        };
        let updated = event_call(io, ask).await?;
        written = revision(&updated, &instances);
    }
    if pending.is_empty() {
        return Ok(written);
    }

    let read = (!wrote).then_some((current, instances));
    write_occurrences(io, id, ical, read, send_updates)
        .await
        .map_err(|err| occurrence_failure(id, err))
}

/// Writes each occurrence `ical` holds otherwise than the series `id`,
/// answering the entry's revision once all landed, else the first error.
///
/// The series is the one `read`, unless the master was written since,
/// which can change its instances.
async fn write_occurrences(
    io: Io<GcalCall>,
    id: &str,
    ical: &str,
    read: Option<(GcalEvent, Vec<GcalEvent>)>,
    send_updates: GcalSendUpdates,
) -> Result<Option<String>, BridgeError> {
    let (master, instances) = match read {
        Some(read) => read,
        None => series_call(io, id).await?,
    };
    let server = entry(master.clone(), &instances).ical;

    let mut failures = Vec::new();
    for change in occurrence_changes(ical, &server)? {
        let written = write_occurrence(io, id, &master, &instances, &change, send_updates).await;
        if let Err(err) = written {
            warn!(
                "cannot write occurrence {} of event {id}: {err}",
                change.stamp()
            );
            failures.push(err);
        }
    }

    if let Some(err) = parts_failure(failures) {
        return Err(err);
    }
    let (master, instances) = series_call(io, id).await?;
    Ok(revision(&master, &instances))
}

/// Adds the guests `ical` names to the series `id`, Google inviting them
/// to it and to each occurrence it overrides; answers the entry's
/// revision.
async fn invite(io: Io<GcalCall>, id: &str, ical: &str) -> Result<Option<String>, BridgeError> {
    let current = event_call(io, GcalAsk::Event(id.to_string())).await?;
    let event = GcalEvent::from_ical(ical.as_bytes())
        .map_err(|err| err.to_string())?
        .merge(&current);
    let ask = GcalAsk::Update {
        id: id.to_string(),
        event: Box::new(event),
        etag: current.etag.clone(),
        send_updates: GcalSendUpdates::All,
    };
    event_call(io, ask).await?;
    let (master, instances) = series_call(io, id).await?;
    Ok(revision(&master, &instances))
}

/// Writes one occurrence of the series `id` through its instance: among
/// the changed and cancelled ones read with the series, else among the
/// instances of a window around it, each told by the identity its
/// projection gives it.
async fn write_occurrence(
    io: Io<GcalCall>,
    id: &str,
    master: &GcalEvent,
    instances: &[GcalEvent],
    change: &OccurrenceChange,
    send_updates: GcalSendUpdates,
) -> Result<(), BridgeError> {
    let instance = match held_instance(master, instances, change) {
        Some(instance) => Some(instance),
        None => {
            let (start, end) = occurrence_window(change.id);
            let ask = GcalAsk::Instances {
                id: id.to_string(),
                start,
                end,
            };
            let GcalReply::Instances(window) = call(io, ask).await else {
                return Err(out_of_step());
            };
            held_instance(master, &window?, change)
        }
    };

    match occurrence_action(id, instance, change)? {
        OccurrenceAction::Nothing => Ok(()),
        OccurrenceAction::Delete { handle, etag } => {
            let ask = GcalAsk::Delete {
                id: handle,
                etag,
                send_updates,
            };
            deleted(delete_call(io, ask).await)
        }
        OccurrenceAction::Replace {
            handle,
            event,
            etag,
        } => {
            let ask = GcalAsk::Update {
                id: handle,
                event,
                etag,
                send_updates,
            };
            event_call(io, ask).await.map(drop)
        }
    }
}

/// Asks one call, answering its reply.
async fn call(io: Io<GcalCall>, ask: GcalAsk) -> GcalReply {
    io.r#yield::<GcalCall, _, _>(ask, identity).await
}

/// Asks a call answering one event.
async fn event_call(io: Io<GcalCall>, ask: GcalAsk) -> Result<GcalEvent, BridgeError> {
    match call(io, ask).await {
        GcalReply::Event(event) => event,
        _ => Err(out_of_step()),
    }
}

/// Reads the series `id`.
async fn series_call(
    io: Io<GcalCall>,
    id: &str,
) -> Result<(GcalEvent, Vec<GcalEvent>), BridgeError> {
    match call(io, GcalAsk::Series(id.to_string())).await {
        GcalReply::Series(series) => series,
        _ => Err(out_of_step()),
    }
}

/// Asks a delete.
async fn delete_call(io: Io<GcalCall>, ask: GcalAsk) -> Result<(), BridgeError> {
    match call(io, ask).await {
        GcalReply::Deleted(deleted) => deleted,
        _ => Err(out_of_step()),
    }
}

/// A reply of another call than the one asked: nothing more is asked.
fn out_of_step() -> BridgeError {
    "Google entry write answered out of step".into()
}

#[cfg(test)]
mod tests;
