//! # Floor walk
//!
//! A mailbox's floor ([`Floor`]): the `Date` of the `count`th newest
//! message below a ceiling, an order statistic which one message imported
//! years back cannot drag down.
//!
//! An app-owned coroutine: the walk is the app's, each step ([`FloorAsk`])
//! one command or cached read its driver runs on the session as it would
//! alone ([`ImapSession::floor`]). Where the server sorts (RFC 5256), the
//! messages below the ceiling are read by `UID SORT` newest first, within
//! 90 days of it, then a year, then all of them. Elsewhere the newest UIDs
//! are sampled, then the sample's floor is checked against a search.
//!
//! [`ImapSession::floor`]: crate::mail::imap::ImapSession::floor

use io_free::{io::Io, vocab::Request};
use jiff::Timestamp;
use log::debug;

use crate::{
    error::BridgeError,
    mail::{
        imap::{SAMPLE_WIDENINGS, SECONDS_A_DAY, SORT_WINDOWS_DAYS, epoch_day, settled},
        listing::{Floor, IMAP_PAGE, Scope},
    },
};

/// One step of a floor walk ([`imap_floor`]), which the driver runs as a
/// command or a cached read of its own.
pub struct FloorStep;

impl Request for FloorStep {
    type Params = FloorAsk;
    type Output<'a> = FloorRead;
}

/// What a floor walk asks next.
#[derive(Debug, Eq, PartialEq)]
pub enum FloorAsk {
    /// The UIDs below `ceiling` in `Date` order, newest first, within
    /// `window` days of it (all of them without one): `UID SORT`, once
    /// per session.
    Sorted {
        ceiling: Option<String>,
        window: Option<i64>,
    },
    /// The UIDs of a scope, newest first, searched once per session.
    Scoped(Scope),
    /// The UIDs of a scope, newest first, searched again.
    Searched(Scope),
    /// The dates of some UIDs, in their order, a UID gone left out: their
    /// header fields, those read already taken from the session's cache.
    Dates(Vec<u32>),
}

/// What a step of a floor walk answered.
pub enum FloorRead {
    /// The UIDs found.
    Uids(Result<Vec<u32>, BridgeError>),
    /// The dates read.
    Dates(Result<Vec<Dated>, BridgeError>),
}

/// What a floor reads of one message.
#[derive(Clone, Debug, Default)]
pub struct Dated {
    /// Its `Date` header, RFC 3339.
    pub date: Option<String>,
    /// When the server received it (`INTERNALDATE`).
    pub received: Option<Timestamp>,
}

/// Asks the walk's next UIDs and hands them back.
async fn uids(io: Io<FloorStep>, ask: FloorAsk) -> Result<Vec<u32>, BridgeError> {
    match io.r#yield::<FloorStep, _, _>(ask, |read| read).await {
        FloorRead::Uids(uids) => uids,
        FloorRead::Dates(_) => Err(out_of_turn()),
    }
}

/// Asks the dates of `uids` and hands them back.
async fn dates(io: Io<FloorStep>, uids: &[u32]) -> Result<Vec<Dated>, BridgeError> {
    let ask = FloorAsk::Dates(uids.to_vec());
    match io.r#yield::<FloorStep, _, _>(ask, |read| read).await {
        FloorRead::Dates(dates) => dates,
        FloorRead::Uids(_) => Err(out_of_turn()),
    }
}

/// The failure of a step answered by another's reply.
fn out_of_turn() -> BridgeError {
    "A floor step was answered out of turn".into()
}

/// Sets `floor` to the `count`th newest `Date` of `mailbox` below its
/// ceiling: by `UID SORT` where the server `sorts`, else from the newest
/// UIDs. `now` stands for an open ceiling.
pub async fn imap_floor(
    io: Io<FloorStep>,
    mailbox: &str,
    sorts: bool,
    floor: &mut Floor,
    now: Timestamp,
) -> Result<(), BridgeError> {
    match sorts {
        true => sorted(io, floor).await,
        false => sampled(io, mailbox, floor, now).await,
    }
}

/// The floor by `UID SORT`: the messages below the ceiling in `Date`
/// order, newest first, within 90 days of it, then a year, then all of
/// them, until `count` dated ones are found.
async fn sorted(io: Io<FloorStep>, floor: &mut Floor) -> Result<(), BridgeError> {
    let ceiling = floor.scope().until.clone();
    let count = floor.count();
    for window in SORT_WINDOWS_DAYS {
        let mut attempt = Floor::new(ceiling.as_deref(), count);
        let ask = FloorAsk::Sorted {
            ceiling: ceiling.clone(),
            window,
        };
        let found = uids(io, ask).await?;
        'read: for chunk in found.chunks(count.min(IMAP_PAGE)) {
            for dated in dates(io, chunk).await? {
                if attempt.take(dated.date.as_deref()) {
                    break 'read;
                }
            }
        }
        if attempt.full() || window.is_none() {
            *floor = attempt;
            return Ok(());
        }
    }
    Ok(())
}

/// The floor without `SORT`, from the newest UIDs below the ceiling.
///
/// `count`, then a sample doubled up to [`SAMPLE_WIDENINGS`] times until
/// a part holds nothing dated or received at or above the `count`th
/// `Date`: UIDs grow with arrival, so older mail lies below, imports aside.
/// The sample's floor is then checked ([`checked`]).
async fn sampled(
    io: Io<FloorStep>,
    mailbox: &str,
    floor: &mut Floor,
    now: Timestamp,
) -> Result<(), BridgeError> {
    let found = uids(io, FloorAsk::Scoped(floor.scope().clone())).await?;
    let mut read = 0;
    let mut part = floor.count().min(IMAP_PAGE);
    for _ in 0..=SAMPLE_WIDENINGS {
        let chunk = &found[read..found.len().min(read + part)];
        if chunk.is_empty() {
            return Ok(());
        }
        let mut newer = false;
        let mut received = Vec::with_capacity(chunk.len());
        for dated in dates(io, chunk).await? {
            newer |= floor.offer(dated.date.as_deref());
            received.extend(dated.received);
        }
        read += chunk.len();
        part = read.min(IMAP_PAGE);

        if settled(floor, newer, &received) {
            break;
        }
    }
    let Some(unread) = found.get(read).copied() else {
        return Ok(());
    };
    debug!(
        "{mailbox}: floor sampled from the newest {read} of {} UIDs",
        found.len()
    );
    checked(io, mailbox, floor, unread, now).await
}

/// Reads what the round's search names at or below `unread` into `floor`.
async fn checked(
    io: Io<FloorStep>,
    mailbox: &str,
    floor: &mut Floor,
    unread: u32,
    now: Timestamp,
) -> Result<(), BridgeError> {
    let Some(at) = floor.floor().and_then(|at| at.parse::<Timestamp>().ok()) else {
        return Ok(());
    };
    let round = Scope {
        since: floor.floor().map(String::from),
        until: floor.scope().until.clone(),
    };
    let mut found = uids(io, FloorAsk::Scoped(round.clone())).await?;
    let beyond = found.iter().filter(|uid| **uid <= unread).count();
    if beyond > floor.count() {
        debug!("{mailbox}: {beyond} messages below the sample since its floor");
        found = floor_day(io, &round, at, floor.count(), found, now).await?;
    }
    let unsampled: Vec<u32> = found.into_iter().filter(|uid| *uid <= unread).collect();
    for chunk in unsampled.chunks(IMAP_PAGE) {
        for dated in dates(io, chunk).await? {
            floor.offer(dated.date.as_deref());
        }
    }
    Ok(())
}

/// The round's UIDs from the last day naming `count`, by `SENTSINCE` alone,
/// bisecting the days between the floor `at` and the ceiling (`now` for
/// none).
async fn floor_day(
    io: Io<FloorStep>,
    round: &Scope,
    at: Timestamp,
    count: usize,
    mut found: Vec<u32>,
    now: Timestamp,
) -> Result<Vec<u32>, BridgeError> {
    let top = round
        .until
        .as_deref()
        .and_then(|until| until.parse::<Timestamp>().ok())
        .unwrap_or(now);
    let mut low = epoch_day(at);
    let mut high = epoch_day(top) + 1;
    while high - low > 1 {
        let day = low + (high - low) / 2;
        let since = Timestamp::from_second(day * SECONDS_A_DAY).map_err(|err| err.to_string())?;
        let ask = FloorAsk::Searched(Scope {
            since: Some(since.to_string()),
            until: round.until.clone(),
        });
        let searched = uids(io, ask).await?;
        if searched.len() >= count {
            low = day;
            found = searched;
        } else {
            high = day;
        }
    }
    Ok(found)
}

#[cfg(test)]
mod tests;
