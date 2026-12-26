//! # Graph entry writes
//!
//! The writes of a Graph entry whose order matters, as app-owned
//! coroutines: a series created whole and undone when it does not land
//! ([`graph_series_create`]), and a master patched before the occurrences
//! it holds otherwise ([`graph_entry_update`]).
//!
//! The order of the calls and what each answer decides are the app's;
//! each call is one request of Graph, or one read of a series
//! ([`GraphCall`]), which [`Msgraph`](crate::client::msgraph::Msgraph)
//! runs as it ran them before.

use core::convert::identity;

use io_free::{io::Io, vocab::Request};
use io_msgraph::v1::rest::users::events::MsgraphEvent;
use log::warn;

use crate::{
    calendar::{
        EventRef,
        msgraph::{
            CreatePlan, EntryPlan, InstanceWrite, create_failure, create_plan, entry_failure,
            entry_plan, held_instance, occurrence_write,
        },
        occurrence::{OccurrenceChange, occurrence_changes, occurrence_window, refuse_ranges},
    },
    error::{BridgeError, parts_failure},
};

/// The calls a Graph entry write asks, each answered as one read or one
/// request.
pub struct GraphCall;

impl Request for GraphCall {
    type Params = GraphAsk;
    type Output<'a> = GraphReply;
}

/// One call a Graph entry write asks.
#[derive(Debug)]
pub enum GraphAsk {
    /// The master `ical` files in `calendar`, read back to check it kept
    /// its UID.
    CreateMaster { calendar: String, ical: String },
    /// The event `id` and the exceptions of its series.
    Series(String),
    /// The event `id` as the projection reads it.
    Event(String),
    /// The instances of the series `id` between two instants, every page.
    Instances {
        id: String,
        start: String,
        end: String,
    },
    /// A patch of the event `id`.
    Patch {
        id: String,
        patch: Box<MsgraphEvent>,
    },
    /// A delete of the event `id`.
    Remove(String),
}

/// The answer of one [`GraphAsk`].
pub enum GraphReply {
    /// The id and revision of the master filed.
    Created(Result<EventRef, BridgeError>),
    /// A series and its exceptions.
    Series(Result<(MsgraphEvent, Vec<MsgraphEvent>), BridgeError>),
    /// The event a read or a patch answers.
    Event(Result<MsgraphEvent, BridgeError>),
    /// The instances of a window.
    Instances(Result<Vec<MsgraphEvent>, BridgeError>),
    /// A delete.
    Removed(Result<(), BridgeError>),
}

/// Files `ical` in `calendar` as [`create_plan`] says: its master alone,
/// or for a series setting occurrences apart the master without its
/// attendees, each occurrence through its instance, then the attendees,
/// Graph inviting them once. A series not landing whole is deleted again
/// ([`create_failure`]).
pub async fn graph_series_create(
    io: Io<GraphCall>,
    calendar: &str,
    ical: &str,
) -> Result<EventRef, BridgeError> {
    let CreatePlan { whole, quiet } = create_plan(ical)?;
    let master = quiet.as_deref().unwrap_or(ical);
    let ask = GraphAsk::CreateMaster {
        calendar: calendar.to_string(),
        ical: master.to_string(),
    };
    let GraphReply::Created(created) = call(io, ask).await else {
        return Err(out_of_step());
    };
    let created = created?;
    if !whole {
        return Ok(created);
    }

    let id = created.id;
    let written = match write_occurrences(io, &id, master, None).await {
        Ok(change_key) => match &quiet {
            Some(_) => invite(io, &id, ical).await,
            None => Ok(change_key),
        },
        Err(err) => Err(err),
    };
    match written {
        Ok(change_key) => Ok(EventRef {
            id,
            etag: change_key,
        }),
        Err(err) => {
            if let Err(undo) = remove_call(io, &id).await {
                warn!("cannot delete series {id} again: {undo}");
            }
            Err(create_failure(calendar, err))
        }
    }
}

/// Writes the entry `id` from `ical` on `if_match`: the master, patched
/// from the server copy, then each occurrence.
///
/// The patch is what changed against the copy `if_match` checked. An
/// occurrence not landing answers 412 once the rest is written, the edit
/// staying staged; refused for good alone, a refusal, not a wait
/// ([`entry_failure`]).
pub async fn graph_entry_update(
    io: Io<GraphCall>,
    id: &str,
    ical: &str,
    if_match: Option<&str>,
) -> Result<Option<String>, BridgeError> {
    refuse_ranges(ical, "Microsoft Graph")?;
    let (current, exceptions) = series_call(io, id).await?;
    let EntryPlan { patch, occurrences } = entry_plan(id, ical, &current, &exceptions, if_match)?;

    let wrote = patch.is_some();
    let mut change_key = current.change_key.clone();
    if let Some(patch) = patch {
        change_key = patch_call(io, id, patch).await?.change_key;
    }
    if !occurrences {
        return Ok(change_key);
    }

    let read = (!wrote).then_some((current, exceptions));
    write_occurrences(io, id, ical, read)
        .await
        .map_err(|err| entry_failure(id, err))
}

/// Writes each occurrence `ical` holds otherwise than the series `id`,
/// answering the master's revision once all landed, else the first error.
///
/// The series is the one `read`, unless the master was written since:
/// Exchange discards the exceptions when a series' pattern moves.
async fn write_occurrences(
    io: Io<GraphCall>,
    id: &str,
    ical: &str,
    read: Option<(MsgraphEvent, Vec<MsgraphEvent>)>,
) -> Result<Option<String>, BridgeError> {
    let (master, exceptions) = match read {
        Some(read) => read,
        None => series_call(io, id).await?,
    };
    let held: Vec<&MsgraphEvent> = exceptions.iter().collect();
    let server = master.to_ical_series(&held);

    let mut failures = Vec::new();
    for change in occurrence_changes(ical, &server)? {
        if let Err(err) = write_occurrence(io, id, &master, &exceptions, &change).await {
            warn!(
                "cannot write occurrence {} of event {id}: {err}",
                change.stamp()
            );
            failures.push(err);
        }
    }

    match parts_failure(failures) {
        None => {
            let GraphReply::Event(event) = call(io, GraphAsk::Event(id.to_string())).await else {
                return Err(out_of_step());
            };
            Ok(event?.change_key)
        }
        Some(err) => Err(err),
    }
}

/// Adds the attendees `ical` names to the series `id`, Graph inviting
/// them to it and to each occurrence it sets apart; answers its revision.
async fn invite(io: Io<GraphCall>, id: &str, ical: &str) -> Result<Option<String>, BridgeError> {
    let event = MsgraphEvent::create_from_ical(ical.as_bytes()).map_err(|err| err.to_string())?;
    let patch = MsgraphEvent {
        attendees: event.attendees,
        ..Default::default()
    };
    Ok(patch_call(io, id, patch).await?.change_key)
}

/// Writes one occurrence of the series `id` through its instance: among
/// the exceptions read with the series, else among the instances of a
/// window around it, each told by the identity its projection gives it.
async fn write_occurrence(
    io: Io<GraphCall>,
    id: &str,
    master: &MsgraphEvent,
    exceptions: &[MsgraphEvent],
    change: &OccurrenceChange,
) -> Result<(), BridgeError> {
    let instance = match held_instance(master, exceptions, change) {
        Some(instance) => Some(instance.id.clone()),
        None => {
            let (start, end) = occurrence_window(change.id);
            let ask = GraphAsk::Instances {
                id: id.to_string(),
                start,
                end,
            };
            let GraphReply::Instances(listed) = call(io, ask).await else {
                return Err(out_of_step());
            };
            held_instance(master, &listed?, change).map(|instance| instance.id.clone())
        }
    };

    match occurrence_write(id, instance, change)? {
        None => Ok(()),
        Some(InstanceWrite::Delete(instance)) => match remove_call(io, &instance).await {
            Err(err) if err.status == Some(404) => Ok(()),
            deleted => deleted,
        },
        Some(InstanceWrite::Patch(instance, patch)) => {
            patch_call(io, &instance, *patch).await.map(drop)
        }
    }
}

/// Asks one call, answering its reply.
async fn call(io: Io<GraphCall>, ask: GraphAsk) -> GraphReply {
    io.r#yield::<GraphCall, _, _>(ask, identity).await
}

/// Reads the series `id`.
async fn series_call(
    io: Io<GraphCall>,
    id: &str,
) -> Result<(MsgraphEvent, Vec<MsgraphEvent>), BridgeError> {
    match call(io, GraphAsk::Series(id.to_string())).await {
        GraphReply::Series(series) => series,
        _ => Err(out_of_step()),
    }
}

/// Patches the event `id`, answering it as patched.
async fn patch_call(
    io: Io<GraphCall>,
    id: &str,
    patch: MsgraphEvent,
) -> Result<MsgraphEvent, BridgeError> {
    let ask = GraphAsk::Patch {
        id: id.to_string(),
        patch: Box::new(patch),
    };
    match call(io, ask).await {
        GraphReply::Event(event) => event,
        _ => Err(out_of_step()),
    }
}

/// Deletes the event `id`.
async fn remove_call(io: Io<GraphCall>, id: &str) -> Result<(), BridgeError> {
    match call(io, GraphAsk::Remove(id.to_string())).await {
        GraphReply::Removed(removed) => removed,
        _ => Err(out_of_step()),
    }
}

/// A reply of another call than the one asked: nothing more is asked.
fn out_of_step() -> BridgeError {
    "Graph entry write answered out of step".into()
}

#[cfg(test)]
mod tests;
