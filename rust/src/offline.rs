//! # Offline engine
//!
//! The io-pimdir bridge: runs the engine's verbs (sync, upgrade, mutate) to
//! completion, upcalling the Java `OfflineDriver` with one JSON envelope per
//! request ([`wire`]).
//!
//! Storage yields are served by the Java pimdir store, remote ones by the
//! domain exports. Yields are batched, so JNI chatter scales with sync
//! phases, not items. Java computes content hashes, the engine only
//! compares them; summaries are typed rows (STORAGE Annex A, [`summary`]).

pub mod blobs;
pub mod merge;
pub mod shape;
pub mod store;
pub mod summary;
pub mod wire;

use core::{future::Future, pin::pin};

use std::collections::BTreeMap;

use io_free::{
    buffer::ReadBufferNone,
    io::Io,
    pump::{Pump, PumpState},
};
use io_pimdir::{
    change::{PimdirChangeKey, PimdirWriteOp},
    collection::{PimdirCheckpoint, PimdirCoverage, PimdirCursor, PimdirRound, PimdirScope},
    coroutine::{
        PimdirEngine, PimdirEngineOutput, PimdirEngineYield, PimdirRemoteOutput, PimdirRemoteYield,
        PimdirStoreOutput, PimdirStoreYield, PimdirWritten,
    },
    load::{PimdirBindingRefusal, PimdirLoadSelection, PimdirLoaded},
    mutate::{PimdirMutateParams, PimdirMutation, pimdir_mutate},
    object::{PimdirHash, PimdirHeldObject},
    placement::{PimdirHandle, PimdirLinkId, PimdirPlacement},
    remote::{
        PimdirEnumerate, PimdirFetchedBody, PimdirFetchedItem, PimdirListing, PimdirPushOutcome,
        PimdirPushResult, PimdirTier,
    },
    summary::PimdirSummary,
    sync::{PimdirPushRights, PimdirSyncOptions, PimdirSyncParams, PimdirSyncReport, pimdir_sync},
    upgrade::{PimdirUpgradeOptions, PimdirUpgradeParams, pimdir_upgrade},
};
use serde::Deserialize;
use serde_json::{from_str, to_value};

use crate::{
    client::Host,
    error::BridgeError,
    mail::unbase64,
    offline::wire::{
        ChangeJson, ErrorJson, FetchedJson, ListingJson, LoadSelectionJson, LoadedJson, LookupJson,
        MutateFailureJson, MutateReportJson, MutationJson, PushedJson, ScopeJson, SnapshotJson,
        SyncReportJson, TierJson, UpgradeReportJson, VerifiedJson, WriteOpJson, WrittenJson,
        YieldJson, checkpoint_str, cursor_str,
    },
};

/// pimdir's role (STORAGE §14) for the collection written to when none is
/// named.
pub const DEFAULT_ROLE: &str = "default";

/// The role of a collection the source does or does not call its default.
pub fn default_role(default: bool) -> String {
    if default { DEFAULT_ROLE } else { "" }.into()
}

/// What one sync pass reconciles, and how.
pub struct OfflineSync<'a> {
    /// The collection reconciled with its remote.
    pub collection: &'a str,
    /// Whether the checkpoint is ignored and the whole remote enumerated.
    pub full: bool,
    /// Whether bodies are pushed.
    ///
    /// Never for an immutable kind: a body stored by a read reads as a local
    /// edit and would withhold the flags beside it in the pushed update.
    pub content: bool,
    /// The mail scope's floor on the `Date` header (SYNC §5), empty for none.
    pub since: &'a str,
    /// Whether the checkpoint is bound to the scope it was made under.
    ///
    /// A Graph delta link under a `$filter` is; IMAP `CHANGEDSINCE`, Gmail
    /// history and JMAP state are not, so a widening lists only its band.
    pub scope_bound: bool,
    /// Whether the caller confirmed the absences a round finds, so one
    /// finding most of its scope absent, or a listing naming no member,
    /// closes rather than parks (SYNC §5).
    pub accept_absences: bool,
}

/// The engine's driver: the host whose `OfflineDriver` services its yields.
pub struct Driver<H> {
    host: H,
    dated: Dated,
    /// The collection the run last loaded, which a lookup names so the
    /// store reads the holders' server object ids of its source (SYNC §6).
    loaded: Option<String>,
}

impl OfflineSync<'_> {
    /// The params of the sync the pass runs.
    pub fn params(&self) -> PimdirSyncParams {
        let scope = match self.since.is_empty() {
            true => PimdirScope::unbounded(),
            false => PimdirScope::since(self.since),
        };
        let opts = PimdirSyncOptions {
            full: self.full,
            scope,
            accept_absences: self.accept_absences,
            ..sync_options(self.content)
        };

        let mut params = PimdirSyncParams::new(self.collection, opts);
        params.scope_bound = self.scope_bound;
        params
    }
}

/// The engine's verbs, run to completion through the Java driver.
impl<H: Host> Driver<H> {
    /// Reconciles a collection with its remote, returning the sync report.
    pub fn sync(&mut self, sync: &OfflineSync) -> Result<SyncReportJson, BridgeError> {
        let mut report = PimdirSyncReport::default();
        self.drive(|io| pimdir_sync(io, sync.params(), &mut report))?
            .map_err(|err| err.to_string())?;

        Ok(SyncReportJson::from(&report))
    }

    /// Raises `collection`'s `handles` to the full tier, returning the
    /// upgrade report.
    ///
    /// Bodies are deduped by link id against the object store. The meta tier
    /// is never asked: a mail listing names its members, other domains name
    /// theirs from full bodies. A divergence whose body it fetches is settled
    /// by the options the collection's sync runs under (SYNC §6), `content`
    /// being whether that sync pushes bodies.
    pub fn upgrade(
        &mut self,
        collection: &str,
        handles: Vec<String>,
        content: bool,
    ) -> Result<UpgradeReportJson, BridgeError> {
        let params = upgrading(collection, handles, content);
        let report = self.drive(|io| pimdir_upgrade(io, params))?;

        Ok(UpgradeReportJson::from(&report))
    }

    /// Applies a local mutation to `collection`, never touching the remote.
    ///
    /// A refusal of the engine's keeps its code: an edit made over a body
    /// another write replaced since is `body-replaced` (SYNC §7).
    pub fn mutate(
        &mut self,
        collection: &str,
        mutation: &str,
    ) -> Result<MutateReportJson, MutateFailureJson> {
        let params = mutating(collection, mutation)?;
        let report = self
            .drive(|io| pimdir_mutate(io, params))?
            .map_err(|err| MutateFailureJson::from(&err))?;

        Ok(MutateReportJson::from(&report))
    }
}

/// The params of the upgrade raising `handles` of `collection` to the full
/// tier, under the options its sync runs under.
pub fn upgrading(collection: &str, handles: Vec<String>, content: bool) -> PimdirUpgradeParams {
    let handles = handles.into_iter().map(PimdirHandle::from).collect();
    let mut params = PimdirUpgradeParams::new(collection, handles, PimdirTier::Full);
    params.options = PimdirUpgradeOptions::from(&sync_options(content));
    params
}

/// The params of a mutation's wire JSON on `collection`.
///
/// A copy or a move into a target its source does not sync is staged by
/// the Java owner under the source syncing it, with no origin, and one
/// into a target no source syncs is refused (`target-unsynced`, SYNC §7).
pub fn mutating(collection: &str, mutation: &str) -> Result<PimdirMutateParams, String> {
    let mutation: MutationJson =
        from_str(mutation).map_err(|err| format!("Invalid mutation: {err}"))?;
    let syncs_target = mutation.syncs_target();
    let target_synced = mutation.target_synced();
    let mutation = PimdirMutation::try_from(mutation)?;

    let mut params = PimdirMutateParams::new(collection, mutation);
    params.syncs_target = syncs_target;
    params.target_synced = target_synced;
    Ok(params)
}

/// The options every sync of the app runs under, `content` whether it
/// pushes bodies; an upgrade settles a divergence by the same (SYNC §6).
fn sync_options(content: bool) -> PimdirSyncOptions {
    PimdirSyncOptions {
        push: true,
        rights: PimdirPushRights {
            content,
            ..PimdirPushRights::all()
        },
        ..Default::default()
    }
}

/// The summaries a load carried, by collection and handle or link id.
///
/// A load carries a mail placement's `Date`, `Subject` and sender and what
/// its body told alone, all the engine reads: the date for a round's scope
/// (SYNC §5), the three to tell a listed member reusing a `Message-ID` from
/// the pending create it would land, the rest kept over a listing (SYNC
/// §6); and a file's summary whole. A write handing one back unchanged,
/// under its handle, link id or origin, goes out with none to keep the
/// stored row.
#[derive(Default)]
struct Dated(BTreeMap<(String, String), PimdirSummary>);

impl Dated {
    /// Records the summaries a load reply carried.
    fn record(&mut self, output: &PimdirEngineOutput) {
        let PimdirEngineOutput::Store(PimdirStoreOutput::Load(loaded)) = output else {
            return;
        };
        for placement in &loaded.placements {
            if let Some(summary) = &placement.summary {
                let collection = placement.collection.as_str().to_string();
                if let Some(link) = &placement.link_id {
                    let key = (collection.clone(), link_key(link.as_str()));
                    self.0.insert(key, summary.clone());
                }
                let key = (collection, placement.handle.as_str().to_string());
                self.0.insert(key, summary.clone());
            }
        }
    }

    /// The request with every loaded summary it would write back taken out.
    fn strip(&self, request: PimdirEngineYield) -> PimdirEngineYield {
        let ops = match request {
            PimdirEngineYield::Store(PimdirStoreYield::Write(ops)) if !self.0.is_empty() => ops,
            request => return request,
        };
        let ops = ops
            .into_iter()
            .map(|op| match op {
                PimdirWriteOp::UpsertPlacement(mut placement) => {
                    let collection = placement.collection.as_str().to_string();
                    let mut keys =
                        vec![(collection.clone(), placement.handle.as_str().to_string())];
                    if let Some(link) = &placement.link_id {
                        keys.push((collection, link_key(link.as_str())));
                    }
                    if let Some(origin) = &placement.origin
                        && matches!(placement.summary, Some(PimdirSummary::Mail(_)))
                    {
                        keys.push((
                            origin.collection.as_str().to_string(),
                            origin.handle.as_str().to_string(),
                        ));
                    }
                    let dated = keys
                        .iter()
                        .any(|key| self.0.get(key) == placement.summary.as_ref());
                    if placement.summary.is_some() && dated {
                        placement.summary = None;
                    }
                    PimdirWriteOp::UpsertPlacement(placement)
                }
                other => other,
            })
            .collect();
        PimdirEngineYield::Store(PimdirStoreYield::Write(ops))
    }
}

/// A link id as a [`Dated`] key, apart from every handle: no handle is
/// spelled with a leading `U+0002`.
fn link_key(link: &str) -> String {
    format!("\u{2}{link}")
}

impl<H: Host> Driver<H> {
    /// The driver of one engine run over `host`.
    pub fn new(host: H) -> Self {
        Self {
            host,
            dated: Dated::default(),
            loaded: None,
        }
    }

    /// Runs a verb to completion through the Java driver, answering what it
    /// returned, its own failure included; the driver's or the wire's fails
    /// the run, the verb dropped where it stands.
    pub fn drive<F, Fut>(&mut self, verb: F) -> Result<Fut::Output, BridgeError>
    where
        F: FnOnce(Io<PimdirEngine>) -> Fut,
        Fut: Future,
    {
        let verb = pin!(verb(Io::new()));
        let mut pump = Pump::<PimdirEngine, _, _>::new(verb, ReadBufferNone::default());

        loop {
            let (request, answer) = match pump.resume() {
                PumpState::Yielded { request, answer } => (request, answer),
                PumpState::Complete(returned) => return Ok(returned),
            };
            let request = self.dated.strip(request);
            if let PimdirEngineYield::Store(PimdirStoreYield::Load(params)) = &request {
                self.loaded = Some(params.collection.as_str().into());
            }
            let envelope = request_json(&request, self.loaded.as_deref());
            let output = parse_output(&request, &self.host.serve(&envelope)?)?;
            self.dated.record(&output);
            answer.reply(output);
        }
    }
}

/// Serializes one engine request to its JSON envelope, a lookup naming
/// `loaded`, the collection the run last loaded.
fn request_json(request: &PimdirEngineYield, loaded: Option<&str>) -> String {
    use PimdirEngineYield::{Remote, Store};

    let envelope = match request {
        Store(PimdirStoreYield::Load(params)) => YieldJson::Load {
            collection: params.collection.as_str(),
            selection: selection_json(&params.selection),
        },
        Store(PimdirStoreYield::Verify(hashes)) => YieldJson::Verify {
            hashes: hashes.iter().map(PimdirHash::as_str).collect(),
        },
        Store(PimdirStoreYield::Lookup(links)) => YieldJson::Lookup {
            collection: loaded,
            links: links.iter().map(PimdirLinkId::as_str).collect(),
        },
        Store(PimdirStoreYield::Write(ops)) => YieldJson::Write {
            writes: ops.iter().map(WriteOpJson::from).collect(),
        },
        Remote(PimdirRemoteYield::Enumerate(params)) => {
            enumerate_json(params.collection.as_str(), &params.request)
        }
        Remote(PimdirRemoteYield::Fetch(params)) => YieldJson::Fetch {
            collection: params.collection.as_str(),
            handles: params.handles.iter().map(PimdirHandle::as_str).collect(),
            tier: match params.tier {
                PimdirTier::Meta => TierJson::Meta,
                PimdirTier::Full => TierJson::Full,
            },
        },
        Remote(PimdirRemoteYield::Push(params)) => YieldJson::Push {
            collection: params.collection.as_str(),
            changes: params.changes.iter().map(ChangeJson::from).collect(),
        },
    };

    // NOTE: through a `Value`, keys come out alphabetical, as Java expects;
    // a typed tag would lead, and nested mirrors keep declaration order.
    to_value(&envelope).unwrap_or_default().to_string()
}

/// Parses the Java reply to the pending `request` into its output.
///
/// An `error` reply aborts the run keeping the driver's HTTP status: a 401
/// here is what triggers the token refresh upstairs.
fn parse_output(
    request: &PimdirEngineYield,
    reply: &str,
) -> Result<PimdirEngineOutput<'static>, BridgeError> {
    use PimdirEngineYield::{Remote, Store};

    let probe: ErrorJson =
        from_str(reply).map_err(|err| format!("Unreadable driver reply: {err}"))?;
    if let Some(error) = probe.error {
        return Err(BridgeError {
            message: error,
            status: probe.status,
            ..Default::default()
        });
    }

    let output = match request {
        Store(PimdirStoreYield::Load(_)) => {
            let loaded: LoadedJson = parse(reply)?;
            PimdirEngineOutput::Store(PimdirStoreOutput::Load(PimdirLoaded {
                placements: loaded
                    .placements
                    .into_iter()
                    .map(PimdirPlacement::from)
                    .collect(),
                checkpoint: loaded
                    .checkpoint
                    .filter(|token| !token.is_empty())
                    .map(|token| PimdirCheckpoint(token.into_bytes())),
                coverage: loaded.coverage.map(|coverage| PimdirCoverage {
                    scope: coverage.scope.into(),
                    at: coverage.at,
                }),
                round: loaded.round.map(|round| PimdirRound {
                    scope: round.scope.into(),
                    cursor: round
                        .cursor
                        .filter(|cursor| !cursor.is_empty())
                        .map(|cursor| PimdirCursor(cursor.into_bytes())),
                    checkpoint: round
                        .checkpoint
                        .filter(|token| !token.is_empty())
                        .map(|token| PimdirCheckpoint(token.into_bytes())),
                    started_at: round.started_at,
                    band: round.band,
                }),
                unstamped: loaded.unstamped.into_iter().map(PimdirHandle).collect(),
                held: loaded.held.into_iter().map(PimdirHandle).collect(),
                superseded: loaded
                    .superseded
                    .into_iter()
                    .map(|create| (PimdirHandle(create.handle), create.supersedes.into()))
                    .collect(),
                // NOTE: an item conflict is the storage's to state: a
                // placement projecting `Conflict` with no binding conflict
                // and no entry here reads as one nobody has read, which no
                // resolution names (SYNC §7).
                conflicted: loaded
                    .conflicted
                    .into_iter()
                    .map(|item| {
                        let object = item.object.filter(|hash| !hash.is_empty());
                        (PimdirHandle(item.handle), object.map(PimdirHash))
                    })
                    .collect(),
                offered: loaded.offered.into_iter().map(PimdirHandle).collect(),
                folded: loaded.folded.into_iter().map(PimdirHandle).collect(),
                refused: loaded
                    .refused
                    .into_iter()
                    .map(|refusal| {
                        let held = PimdirBindingRefusal {
                            key: PimdirChangeKey(refusal.key),
                            reason: refusal.reason,
                        };
                        (PimdirHandle(refusal.handle), held)
                    })
                    .collect(),
            }))
        }
        Store(PimdirStoreYield::Lookup(_)) => {
            let lookup: LookupJson = parse(reply)?;
            let objects: BTreeMap<PimdirLinkId, Vec<PimdirHeldObject>> = lookup
                .objects
                .into_iter()
                .map(|(link, held)| {
                    let held = held.into_iter().map(Into::into).collect();
                    (PimdirLinkId(link), held)
                })
                .collect();
            PimdirEngineOutput::Store(PimdirStoreOutput::Lookup(objects))
        }
        Store(PimdirStoreYield::Write(_)) => {
            let written: WrittenJson = parse(reply)?;
            PimdirEngineOutput::Store(PimdirStoreOutput::Write(PimdirWritten {
                conflicted: written.conflicted.into_iter().map(PimdirHandle).collect(),
                overruled: written
                    .overruled
                    .into_iter()
                    .map(|kept| (PimdirHandle(kept.handle), PimdirLinkId(kept.link_id)))
                    .collect(),
                adopted: written.adopted.into_iter().map(PimdirHandle).collect(),
                refused: written.refused.into_iter().map(PimdirHandle).collect(),
            }))
        }
        Store(PimdirStoreYield::Verify(_)) => {
            let verified: VerifiedJson = parse(reply)?;
            PimdirEngineOutput::Store(PimdirStoreOutput::Verify(
                verified.verified.into_iter().map(PimdirHash).collect(),
            ))
        }
        Remote(PimdirRemoteYield::Enumerate(_)) => {
            let snapshot: SnapshotJson = parse(reply)?;
            PimdirEngineOutput::Remote(PimdirRemoteOutput::Enumerate(snapshot.into()))
        }
        Remote(PimdirRemoteYield::Fetch(_)) => {
            let fetched: FetchedJson = parse(reply)?;
            let mut items = Vec::with_capacity(fetched.items.len());
            for item in fetched.items {
                // NOTE: a message is bytes and a Java string UTF-8, so a
                // body that is not text crosses in base64.
                let bytes = match (item.body, item.body_base64) {
                    (Some(body), _) => Some(body.into_bytes()),
                    (None, Some(encoded)) => Some(unbase64(&encoded)?),
                    (None, None) => None,
                };
                items.push(PimdirFetchedItem {
                    handle: PimdirHandle(item.handle),
                    link_id: PimdirLinkId(item.link_id),
                    summary: item.summary.map(Into::into),
                    sort_key: item.sort_key.into(),
                    body: match (item.hash, bytes, item.persisted) {
                        (Some(hash), Some(bytes), _) => Some(PimdirFetchedBody::Inline {
                            hash: PimdirHash(hash),
                            bytes,
                        }),
                        (Some(hash), None, Some(size)) => Some(PimdirFetchedBody::Persisted {
                            hash: PimdirHash(hash),
                            size,
                        }),
                        _ => None,
                    },
                    revision: item.revision,
                });
            }
            PimdirEngineOutput::Remote(PimdirRemoteOutput::Fetch(items))
        }
        Remote(PimdirRemoteYield::Push(_)) => {
            let pushed: PushedJson = parse(reply)?;
            let results = pushed
                .results
                .into_iter()
                .map(|result| PimdirPushResult {
                    handle: PimdirHandle(result.handle),
                    outcome: match (result.accepted, result.refused) {
                        (true, _) => PimdirPushOutcome::Accepted,
                        (false, Some(reason)) => PimdirPushOutcome::Refused { reason },
                        (false, None) => PimdirPushOutcome::Rejected,
                    },
                    assigned: result.assigned.map(PimdirHandle),
                    revision: result.revision,
                    relocated: result.relocated,
                })
                .collect();
            PimdirEngineOutput::Remote(PimdirRemoteOutput::Push(results))
        }
    };

    Ok(output)
}

fn parse<'de, T: Deserialize<'de>>(reply: &'de str) -> Result<T, String> {
    from_str(reply).map_err(|err| format!("Unreadable driver reply: {err}"))
}

/// Which placements a load has to return, as the JSON wire states it.
///
/// A floor, not a ceiling: answering more stays correct, while a flag
/// change still reads one row instead of the whole mailbox.
fn selection_json(selection: &PimdirLoadSelection) -> LoadSelectionJson<'_> {
    match selection {
        PimdirLoadSelection::All => LoadSelectionJson::All,
        PimdirLoadSelection::LastPage {
            narrowed,
            enumerated,
        } => LoadSelectionJson::LastPage {
            narrowed: *narrowed,
            enumerated: enumerated
                .as_ref()
                .map(|handles| handles.iter().map(PimdirHandle::as_str).collect()),
        },
        PimdirLoadSelection::Handles(handles) => LoadSelectionJson::Handles {
            handles: handles.iter().map(PimdirHandle::as_str).collect(),
        },
        PimdirLoadSelection::Owing(handles) => LoadSelectionJson::Owing {
            handles: handles.iter().map(PimdirHandle::as_str).collect(),
        },
        PimdirLoadSelection::Links(links) => LoadSelectionJson::Links {
            links: links.iter().map(PimdirLinkId::as_str).collect(),
        },
    }
}

/// The `enumerate` yield on the JSON wire.
///
/// `listing` is a `delta` or a `round` (resumed from `cursor`, `band` for a
/// coverage's gap); `scope` bounds mail on `Date`. The top `cursor` repeats
/// a delta's checkpoint for single-page connectors, absent listing all.
fn enumerate_json<'a>(collection: &'a str, request: &PimdirEnumerate) -> YieldJson<'a> {
    let listing = match &request.listing {
        PimdirListing::Delta(checkpoint) => ListingJson::Delta {
            checkpoint: checkpoint_str(checkpoint),
        },
        PimdirListing::Round { cursor, band } => ListingJson::Round {
            cursor: cursor.as_ref().map(cursor_str),
            band: *band,
        },
        PimdirListing::Head(_) => ListingJson::Head,
    };

    YieldJson::Enumerate {
        collection,
        cursor: request
            .checkpoint()
            .map(checkpoint_str)
            .filter(|c| !c.is_empty()),
        listing,
        scope: ScopeJson::from(&request.scope),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use io_pimdir::{
        change::PimdirWriteOp,
        collection::{PimdirCheckpoint, PimdirCollectionId, PimdirCursor, PimdirScope},
        coroutine::{
            PimdirCollectionLoadParams, PimdirEngineOutput, PimdirEngineYield,
            PimdirItemFetchParams, PimdirRemoteOutput, PimdirRemoteYield, PimdirStoreOutput,
            PimdirStoreYield,
        },
        mutate::pimdir_mutate,
        object::{PimdirHash, PimdirObject},
        placement::PimdirHandle,
        remote::{PimdirEnumerate, PimdirFetchedBody, PimdirListing, PimdirTier},
        sync::{
            PimdirPushRights, PimdirSyncOptions, PimdirSyncParams, PimdirSyncReport, pimdir_sync,
        },
    };
    use serde_json::{Value, from_str, json, to_value};

    use crate::{
        client::Host,
        error::BridgeError,
        offline::{
            Driver, enumerate_json, mutating, parse_output, request_json,
            wire::{MutateFailureJson, SyncReportJson, WriteOpJson},
        },
    };

    /// A Java driver answering each envelope by a function.
    struct Answers<F>(F);

    /// The engine asks for no connection: only [`Host::serve`] answers.
    impl<F: FnMut(Value) -> String> Host for Answers<F> {
        fn read(&mut self, _: &str, _: &mut [u8]) -> Result<usize, BridgeError> {
            unreachable!()
        }

        fn write(&mut self, _: &str, _: &[u8]) -> Result<(), BridgeError> {
            unreachable!()
        }

        fn begin(&mut self, _: &str) -> bool {
            unreachable!()
        }

        fn settle(&mut self, _: &str) {}

        fn reset(&mut self, _: &str) {}

        fn starttls(&mut self, _: &str) -> Result<(), BridgeError> {
            unreachable!()
        }

        fn serve(&mut self, request: &str) -> Result<String, BridgeError> {
            Ok((self.0)(from_str(request).unwrap()))
        }

        fn sleep(&mut self, _: Duration) -> Result<(), BridgeError> {
            unreachable!()
        }
    }

    /// Runs the sync of `collection` under `opts` over `answer`.
    fn synced(
        collection: &str,
        opts: PimdirSyncOptions,
        answer: impl FnMut(Value) -> String,
    ) -> PimdirSyncReport {
        let params = PimdirSyncParams::new(collection, opts);
        let mut report = PimdirSyncReport::default();
        let mut driver = Driver::new(Answers(answer));
        let ran = driver.drive(|io| pimdir_sync(io, params, &mut report));
        ran.unwrap().unwrap();
        report
    }

    /// A round's last page asks its load with what the page states of its
    /// listing, for `list_unstamped_bindings`' `:narrowed` and
    /// `:enumerated` (pimdir SYNC §4, §5).
    #[test]
    fn a_last_page_load_carries_the_enumeration() {
        use io_pimdir::load::PimdirLoadSelection;

        let load = |selection| {
            PimdirEngineYield::Store(PimdirStoreYield::Load(PimdirCollectionLoadParams {
                collection: PimdirCollectionId::from("acct/INBOX"),
                selection,
            }))
        };
        let narrowed: Value = from_str(&request_json(
            &load(PimdirLoadSelection::LastPage {
                narrowed: true,
                enumerated: Some(vec![PimdirHandle("7".into())]),
            }),
            None,
        ))
        .unwrap();
        assert_eq!(
            narrowed["selection"],
            json!({"kind": "lastPage", "narrowed": true, "enumerated": ["7"]})
        );

        let whole: Value = from_str(&request_json(
            &load(PimdirLoadSelection::LastPage {
                narrowed: false,
                enumerated: None,
            }),
            None,
        ))
        .unwrap();
        assert_eq!(
            whole["selection"],
            json!({"kind": "lastPage", "narrowed": false}),
            "no enumeration key, never a null"
        );
    }

    /// The store answers a verification with the bodies it read whole under
    /// their name, and a write with what its merge recorded (STORAGE §7,
    /// SYNC §9).
    #[test]
    fn verify_and_write_replies_reach_the_engine() {
        let verify = PimdirEngineYield::Store(PimdirStoreYield::Verify(vec![
            PimdirHash("a".into()),
            PimdirHash("b".into()),
        ]));
        let envelope: Value = from_str(&request_json(&verify, None)).unwrap();
        assert_eq!(envelope["op"], "verify");
        assert_eq!(envelope["hashes"], json!(["a", "b"]));
        let PimdirEngineOutput::Store(PimdirStoreOutput::Verify(verified)) =
            parse_output(&verify, r#"{"verified": ["b"]}"#).unwrap()
        else {
            panic!("a verification");
        };
        assert_eq!(
            verified.into_iter().collect::<Vec<_>>(),
            [PimdirHash("b".into())]
        );

        let write = PimdirEngineYield::Store(PimdirStoreYield::Write(Vec::new()));
        let PimdirEngineOutput::Store(PimdirStoreOutput::Write(written)) = parse_output(
            &write,
            r#"{"conflicted": ["7"], "overruled": [{"handle": "7", "linkId": "dup:l#7"}]}"#,
        )
        .unwrap() else {
            panic!("a write");
        };
        assert_eq!(written.conflicted, [PimdirHandle("7".into())]);
        assert_eq!(written.overruled[0].1.as_str(), "dup:l#7");
        let PimdirEngineOutput::Store(PimdirStoreOutput::Write(nothing)) =
            parse_output(&write, "{}").unwrap()
        else {
            panic!("a write");
        };
        assert_eq!(nothing, Default::default());
    }

    /// A flag push crosses as two deltas, never a whole set (SYNC §4).
    #[test]
    fn a_flag_push_carries_deltas() {
        use std::collections::BTreeSet;

        use io_pimdir::change::{PimdirChange, PimdirChangeKind};

        use crate::offline::wire::ChangeJson;

        let change = PimdirChange::new(
            &PimdirCollectionId::from("acct/INBOX"),
            PimdirChangeKind::SetFlags {
                handle: PimdirHandle("7".into()),
                add: BTreeSet::from(["\\Seen".to_string()]),
                remove: BTreeSet::from(["\\Flagged".to_string()]),
            },
        );
        let json = to_value(ChangeJson::from(&change)).unwrap();
        assert_eq!(json["op"], "setFlags");
        assert_eq!(json["add"], json!(["\\Seen"]));
        assert_eq!(json["remove"], json!(["\\Flagged"]));
        assert_eq!(json.get("flags"), None);
    }

    #[test]
    fn the_yield_carries_the_listing_and_the_scope() {
        let collection = PimdirCollectionId::from("acct/INBOX");
        let round = to_value(enumerate_json(
            collection.as_str(),
            &PimdirEnumerate {
                listing: PimdirListing::Round {
                    cursor: Some(PimdirCursor(b"7:9".to_vec())),
                    band: false,
                },
                scope: PimdirScope::since("2026-04-01T00:00:00Z"),
            },
        ))
        .unwrap();
        assert_eq!(round["listing"]["kind"], "round");
        assert_eq!(round["listing"]["cursor"], "7:9");
        assert_eq!(round["scope"]["since"], "2026-04-01T00:00:00Z");
        assert_eq!(round["cursor"], Value::Null, "no checkpoint on a round");

        let delta = to_value(enumerate_json(
            collection.as_str(),
            &PimdirEnumerate {
                listing: PimdirListing::Delta(PimdirCheckpoint(b"7:42".to_vec())),
                scope: PimdirScope::unbounded(),
            },
        ))
        .unwrap();
        assert_eq!(delta["listing"]["kind"], "delta");
        assert_eq!(
            delta["cursor"], "7:42",
            "the checkpoint for a one-page connector"
        );
    }

    #[test]
    fn a_body_that_is_not_text_crosses_in_base64() {
        let yielded = PimdirEngineYield::Remote(PimdirRemoteYield::Fetch(PimdirItemFetchParams {
            collection: PimdirCollectionId::from("acct/INBOX"),
            handles: vec![PimdirHandle("7".into())],
            tier: PimdirTier::Full,
        }));
        let reply =
            r#"{"items": [{"handle": "7", "linkId": "7", "hash": "h", "bodyBase64": "/wBh"}]}"#;
        let PimdirEngineOutput::Remote(PimdirRemoteOutput::Fetch(items)) =
            parse_output(&yielded, reply).unwrap()
        else {
            panic!("a fetch");
        };
        let Some(PimdirFetchedBody::Inline { bytes, .. }) = &items[0].body else {
            panic!("an inline body");
        };
        assert_eq!(bytes, &[0xff, 0x00, b'a']);

        let stored = to_value(WriteOpJson::from(&PimdirWriteOp::StoreObject {
            object: PimdirObject {
                hash: PimdirHash("h".into()),
                size: 3,
            },
            body: Some(vec![0xff, 0x00, b'a']),
        }))
        .unwrap();
        assert_eq!(stored["bodyBase64"], "/wBh");
        assert_eq!(stored.get("body"), None, "never a lossy copy beside it");
    }

    /// A pending mail create, as the Java store loads it, lands on its
    /// arrival listed with the same subject, date and sender rather than
    /// being pushed again: the engine tells a member reusing a `Message-ID`
    /// by those three (pimdir SYNC §6), so the load carries all of them.
    #[test]
    fn a_pending_create_lands_on_its_arrival_rather_than_being_pushed() {
        let opts = PimdirSyncOptions {
            push: true,
            rights: PimdirPushRights {
                content: false,
                ..PimdirPushRights::all()
            },
            ..Default::default()
        };
        let loaded = r#"{"placements": [{"collection": "acct/Sent",
            "handle": "\u0001m1@example.com", "linkId": "m1@example.com", "object": "h1",
            "level": "full", "status": "created", "flags": ["\\Seen"],
            "sortKey": "2026-10-08T09:00:00Z", "date": "2026-10-08T09:00:00Z",
            "subject": "Hi", "sender": "jane@example.com"}]}"#;
        let listed = r#"{"items": [{"handle": "900", "linkId": "m1@example.com",
            "flags": ["\\Seen"], "sortKey": "2026-10-08T09:00:00Z",
            "summary": {"component": "mail", "uid": "m1@example.com", "title": "Hi",
            "sender": "jane@example.com", "date": "2026-10-08T09:00:00Z",
            "values": []}}], "complete": false}"#;
        let mut pushed = Vec::new();
        let mut written = Vec::new();

        synced("acct/Sent", opts, |envelope| {
            match envelope["op"].as_str().unwrap() {
                "load" => loaded.to_string(),
                "enumerate" => listed.to_string(),
                "verify" => json!({"verified": envelope["hashes"]}).to_string(),
                "push" => {
                    pushed.extend(envelope["changes"].as_array().unwrap().clone());
                    r#"{"results": []}"#.to_string()
                }
                "write" => {
                    written.extend(envelope["writes"].as_array().unwrap().clone());
                    "{}".to_string()
                }
                _ => "{}".to_string(),
            }
        });

        assert!(pushed.is_empty(), "landed, not pushed again: {pushed:?}");
        assert!(
            written
                .iter()
                .any(|op| op["op"] == "upsert" && op["placement"]["handle"] == "900"),
            "{written:?}"
        );
    }

    /// A pending create superseding a member of its identity, as the Java
    /// store loads it, is pushed naming that member, so the calendar driver
    /// can deliver it by a move (pimdir SYNC §3, §4).
    #[test]
    fn a_superseding_create_is_pushed_naming_the_member_it_moves() {
        let opts = PimdirSyncOptions {
            push: true,
            ..Default::default()
        };
        let loaded = r#"{"placements": [{"collection": "acct/home",
            "handle": "\u0001gate.ics", "linkId": "gate.ics", "object": "h1",
            "level": "full", "status": "created"}],
            "superseded": [{"handle": "\u0001gate.ics", "supersedes":
            {"collection": "acct/work", "handle": "gate.ics", "ifMatch": "e0"}}]}"#;
        let mut pushed = Vec::new();

        synced("acct/home", opts, |envelope| {
            match envelope["op"].as_str().unwrap() {
                "load" => loaded.to_string(),
                "enumerate" => r#"{"items": [], "complete": true}"#.to_string(),
                "verify" => json!({"verified": envelope["hashes"]}).to_string(),
                "push" => {
                    pushed.extend(envelope["changes"].as_array().unwrap().clone());
                    r#"{"results": [{"handle": "\u0001gate.ics", "accepted": true,
                        "assigned": "gate.ics", "revision": "e1"}]}"#
                        .to_string()
                }
                _ => "{}".to_string(),
            }
        });

        assert_eq!(pushed.len(), 1, "{pushed:?}");
        assert_eq!(pushed[0]["op"], "add");
        assert_eq!(
            pushed[0]["supersedes"],
            json!({"collection": "acct/work", "handle": "gate.ics", "ifMatch": "e0"}),
        );
    }

    /// A push Java answers refused crosses as `Refused`: the engine records
    /// the refusal on the binding, its reason scrubbed, and reports it; a
    /// load carrying that refusal back holds the same change, unpushed and
    /// reported again (pimdir SYNC §4, §5).
    #[test]
    fn a_refused_push_is_recorded_then_held() {
        let opts = PimdirSyncOptions {
            push: true,
            ..Default::default()
        };
        let placement = r#"{"collection": "acct/Drafts", "handle": "\u0001m1",
            "linkId": "m1", "object": "h1", "level": "full", "status": "created"}"#;
        let reason = "NO [CANNOT] Bearer abc.def.ghi refused";

        // NOTE: one run, answering the load with `refused` and every push
        // as Java answers a refusal; what it wrote and pushed, and its
        // report's refusals.
        let run = |refused: &str| {
            let loaded = format!(r#"{{"placements": [{placement}], "refused": [{refused}]}}"#);
            let (mut pushed, mut written) = (0, Vec::new());
            let report = synced("acct/Drafts", opts.clone(), |envelope| match envelope["op"]
                .as_str()
                .unwrap()
            {
                "load" => loaded.clone(),
                "enumerate" => r#"{"items": [], "complete": true}"#.to_string(),
                "verify" => json!({"verified": envelope["hashes"]}).to_string(),
                "write" => {
                    written.extend(envelope["writes"].as_array().unwrap().clone());
                    "{}".to_string()
                }
                "push" => {
                    pushed += envelope["changes"].as_array().unwrap().len();
                    json!({"results": [{"handle": "\u{1}m1",
                            "accepted": false, "refused": reason}]})
                    .to_string()
                }
                _ => "{}".to_string(),
            });
            let report = SyncReportJson::from(&report);
            (pushed, written, report.refusals)
        };

        let (pushed, written, refusals) = run("");
        assert_eq!(pushed, 1);
        let refusal = written
            .iter()
            .find(|op| op["op"] == "refusePlacement")
            .unwrap_or_else(|| panic!("no refusal recorded: {written:?}"));
        assert_eq!(refusal["collection"], "acct/Drafts");
        assert_eq!(refusal["handle"], "\u{1}m1");
        let recorded = refusal["reason"].as_str().unwrap();
        assert!(!recorded.contains("abc.def.ghi"), "scrubbed: {recorded}");
        assert_eq!(refusals.len(), 1);
        assert_eq!(refusals[0].handle, "\u{1}m1");

        let held = json!({"handle": "\u{1}m1", "key": refusal["key"],
            "reason": recorded});
        let (pushed, written, refusals) = run(&held.to_string());
        assert_eq!(pushed, 0, "the same change is held");
        assert!(written.iter().all(|op| op["op"] != "refusePlacement"));
        assert_eq!(refusals.len(), 1, "reported while it stands");
    }

    /// The edit `mutation` (its wire JSON) of a placement whose load reply
    /// is `placement` and `conflicted` (Java's JSON), answering the ops it
    /// crosses with, or the refusal's text.
    fn edit_over(
        mutation: &str,
        placement: Value,
        conflicted: Value,
    ) -> Result<Vec<String>, String> {
        let params = mutating("acct/book", mutation)?;
        let loaded = json!({"placements": [placement], "conflicted": conflicted}).to_string();
        let mut written = None;
        let mut driver = Driver::new(Answers(|envelope: Value| {
            match envelope["op"].as_str().unwrap() {
                "load" => loaded.clone(),
                "write" => {
                    let ops = envelope["writes"].as_array().unwrap().iter();
                    let ops = ops.map(|op| op["op"].as_str().unwrap().to_string());
                    written = Some(ops.collect());
                    String::from("{}")
                }
                op => panic!("an edit asked {op}"),
            }
        }));
        let ran = driver.drive(|io| pimdir_mutate(io, params)).unwrap();
        drop(driver);
        ran.map_err(|err| err.to_string())?;
        Ok(written.expect("an edit writes"))
    }

    /// A card's placement on the load reply's wire, its status and its
    /// binding's conflict as stated.
    fn card(status: &str, conflict: Option<(&str, &str)>) -> Value {
        let mut placement = json!({
            "collection": "acct/book", "handle": "a.vcf", "linkId": "uid-a",
            "object": "b1", "level": "full", "sortKey": "", "status": status,
            "base": {"revision": "e1", "object": "b1"},
        });
        if let Some((revision, object)) = conflict {
            placement["conflictRevision"] = revision.into();
            placement["conflictObject"] = object.into();
        }
        placement
    }

    /// The item conflict the Java load states (`conflicted`) reaches the
    /// engine: an ordinary edit over it is refused, staging nothing, and a
    /// resolution naming its diverging body crosses with io-pimdir's
    /// `Settle` before its upsert, which the Java owner hands to the hub
    /// (SYNC §7); an overruling edit, a rule's, crosses with its overrule.
    #[test]
    fn the_loaded_item_conflict_reaches_the_edit() {
        let ordinary =
            r#"{"op": "edit", "handle": "a.vcf", "hash": "b2", "size": 2, "body": "b2"}"#;
        let resolution = r#"{"op": "edit", "handle": "a.vcf", "hash": "b2", "size": 2,
            "body": "b2", "resolves": ["b9"]}"#;
        let overruling = r#"{"op": "edit", "handle": "a.vcf", "hash": "b2", "size": 2,
            "body": "b2", "overrule": true}"#;
        let item = json!([{"handle": "a.vcf", "object": "b9"}]);

        for status in ["conflict", "tombstone"] {
            let refused = edit_over(ordinary, card(status, None), item.clone()).unwrap_err();
            assert!(refused.contains("b9"), "{refused}");
            assert_eq!(
                edit_over(resolution, card(status, None), item.clone()).unwrap(),
                ["storeObject", "settle", "upsert"],
            );
        }
        assert_eq!(
            edit_over(overruling, card("conflict", None), item.clone()).unwrap(),
            ["storeObject", "overrule", "upsert"],
        );

        // NOTE: a projected conflict the load does not state is one nobody
        // has read, which no resolution names.
        let unread = edit_over(resolution, card("conflict", None), Value::Array(vec![]));
        assert!(unread.unwrap_err().contains("an unread body"));
        // NOTE: an item in no conflict takes an ordinary edit, and refuses a
        // resolution of nothing.
        let none = Value::Array(vec![]);
        assert_eq!(
            edit_over(ordinary, card("clean", None), none.clone()).unwrap(),
            ["storeObject", "upsert"],
        );
        assert!(edit_over(resolution, card("clean", None), none).is_err());
    }

    /// A binding's own conflict takes a resolution naming its diverging
    /// body, the base adopting it, and refuses an ordinary edit; one whose
    /// item is conflicted too takes only a resolution naming both.
    #[test]
    fn a_binding_conflict_takes_only_a_resolution_naming_it() {
        let edit = |resolves: &str| {
            format!(
                r#"{{"op": "edit", "handle": "a.vcf", "hash": "b2", "size": 2, "body": "b2"{resolves}}}"#
            )
        };
        let binding = || card("conflict", Some(("e2", "b7")));
        let none = Value::Array(vec![]);
        let item = json!([{"handle": "a.vcf", "object": "b9"}]);

        assert!(edit_over(&edit(""), binding(), none.clone()).is_err());
        assert_eq!(
            edit_over(&edit(r#", "resolves": ["b7"]"#), binding(), none.clone()).unwrap(),
            ["storeObject", "upsert"],
        );
        assert!(edit_over(&edit(r#", "resolves": ["b7"]"#), binding(), item.clone()).is_err());
        assert_eq!(
            edit_over(&edit(r#", "resolves": ["b7", "b9"]"#), binding(), item).unwrap(),
            ["storeObject", "settle", "upsert"],
        );
    }

    /// An edit naming the body it was made over is refused once another
    /// write replaced it, the failure keeping io-pimdir's code for Java to
    /// branch on; a failure of the wire states none.
    #[test]
    fn an_edit_over_a_replaced_body_is_refused_with_its_code() {
        let edit = r#"{"op": "edit", "handle": "a.vcf", "hash": "b2", "size": 2,
            "body": "b2", "ifMatch": "b0"}"#;
        let params = mutating("acct/book", edit).unwrap();
        let mut driver = Driver::new(Answers(|envelope: Value| {
            assert_eq!(envelope["op"], "load", "refused, writing nothing");
            json!({"placements": [card("clean", None)]}).to_string()
        }));
        let ran = driver.drive(|io| pimdir_mutate(io, params)).unwrap();
        let err = ran.unwrap_err();
        let reply = to_value(MutateFailureJson::from(&err)).unwrap();
        assert_eq!(reply["refused"], "body-replaced", "{reply}");
        assert!(reply["error"].as_str().unwrap().contains("b0"), "{reply}");

        let Err(invalid) = mutating("acct/book", "{}") else {
            panic!("a mutation of no op is refused");
        };
        let invalid = MutateFailureJson::from(invalid);
        assert_eq!(to_value(&invalid).unwrap().get("refused"), None);
    }
}
