//! # JMAP contacts
//!
//! The contact verbs of the [`Jmap`] backend (RFC 9610), ContactCards
//! converted to vCards by io-jmap (RFC 9555).
//!
//! The conversion is lossless, unmapped members riding the vCardProps and
//! JSPROP escape hatches. FN maps from name.full only, never derived from
//! the components as RFC 9555 allows: the app never mints a display name.
//!
//! No per-card ETag: the one surfaced is a hash of the card's JSON, which
//! only drives the store's "unchanged, skip" path. An update is guarded by
//! the account state its listing read instead: the cards changed since are
//! read first (`ContactCard/changes`) and not written over, the set naming
//! the state those changes end at (`ifInState`)
//! ([`Jmap::push_cards`]).

use std::{
    collections::{BTreeMap, BTreeSet},
    pin::pin,
};

use io_free::{
    buffer::ReadBufferNone,
    io::Io,
    pump::{Pump, PumpState},
    vocab::Request,
};
use io_jmap::{
    rfc8620::{
        JMAP_CORE_CAPABILITY,
        changes::*,
        error::JmapMethodError,
        session::JmapSession,
        set::{JmapSetError, JmapSetOptions, jmap_set},
    },
    rfc9610::{
        JMAP_CONTACTS_CAPABILITY,
        address_book::{JmapAddressBook, get::*},
        contact_card::{JmapContactCard, changes::*, get::*, query::*, set::*},
    },
};
use secrecy::SecretString;
use serde_json::{Value, from_value};

use crate::{
    client::{
        Host,
        jmap::{IO, Jmap, JmapCalls, etag, jmap_collection_path, page_size, paged, sessions},
    },
    contact::{
        Addressbook, Card, CardDelta,
        push::{PushChange, PushOutcome, rejected, required},
    },
    error::{BridgeError, coroutine_error},
    offline::default_role,
};

/// How many changes one JMAP ContactCard/set call carries: well under
/// every server's advertised maxObjectsInSet, so no session lookup.
const JMAP_SET_CHUNK: usize = 50;

/// JMAP AddressBook and ContactCard verbs.
impl<H: Host> Jmap<'_, H> {
    /// Lists the account's AddressBooks (RFC 9610 section 2.1).
    ///
    /// URLs carry the account-scoped path only, the caller adding the base
    /// it alone knows. Doubles as the onboarding connection check.
    pub fn list_addressbooks(&mut self) -> Result<Vec<Addressbook>, BridgeError> {
        let auth = self.auth.authorization()?;
        let session = self.session()?;
        let api_url = session.api_url.clone();

        let opts = JmapAddressBookGetOptions::default();
        let coroutine = jmap_address_book_get(IO, &session, &auth, opts);
        let out = self.run(&api_url, coroutine)?;

        Ok(out
            .address_books
            .into_iter()
            .map(|book| jmap_addressbook(&session, book))
            .collect())
    }

    /// Creates the vCard as a ContactCard in the AddressBook `book_id`,
    /// under the id the server assigns.
    pub fn create_card(&mut self, book_id: &str, vcard: &str) -> Result<Card, BridgeError> {
        let card = JmapContactCard::from_vcard(vcard).map_err(|err| err.to_string())?;
        let auth = self.auth.authorization()?;
        let session = self.session()?;
        let api_url = session.api_url.clone();

        let create = BTreeMap::from([(
            "c0".to_string(),
            JmapContactCard {
                address_book_ids: BTreeMap::from([(book_id.to_string(), true)]),
                ..card
            },
        )]);
        let args = JmapContactCardSetArgs {
            create: Some(create),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_set(IO, &session, &auth, args);
        let out = self.run(&api_url, coroutine)?;

        if let Some(err) = out.not_created.into_values().next() {
            return Err(format!("The server refused the new contact: {err}").into());
        }
        let id = out
            .created
            .into_values()
            .next()
            .and_then(|created| created.id)
            .ok_or_else(|| "JMAP create response is missing the card id".to_string())?;

        Ok(Card {
            id: id.clone(),
            uri: id,
            etag: None,
            vcard: vcard.to_string(),
            vcard_base64: None,
            books: vec![book_id.to_string()],
        })
    }

    /// Reads the ContactCard `id`, converted to a vCard document.
    pub fn read_card(&mut self, id: &str) -> Result<Card, BridgeError> {
        let auth = self.auth.authorization()?;
        let session = self.session()?;
        let api_url = session.api_url.clone();

        let opts = JmapContactCardGetOptions {
            ids: Some(vec![id.to_string()]),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_get(IO, &session, &auth, opts);
        let out = self.run(&api_url, coroutine)?;

        let card = out
            .cards
            .into_iter()
            .next()
            .ok_or_else(|| format!("JMAP ContactCard `{id}` not found"))?;

        Ok(to_card(card)?)
    }

    /// Lists the ContactCard changes since `since_state`, as
    /// [`JmapCalls::card_delta`] says.
    pub fn changes_cards(
        &mut self,
        since_state: Option<&str>,
    ) -> Result<Option<CardDelta>, BridgeError> {
        let mut calls = self.calls()?;
        let limit = page_size(&calls.session);

        calls.card_delta(since_state, limit)
    }

    /// Runs one `ContactCard/set` as `opts` says, its `ifInState` included,
    /// which io-jmap's ContactCard verb does not carry; [`None`] when the
    /// server refuses it whole for a state the account moved past
    /// (`stateMismatch`).
    fn card_set(
        &mut self,
        session: &JmapSession,
        auth: &SecretString,
        opts: JmapSetOptions<JmapContactCard, JmapContactCardPatch>,
    ) -> Result<Option<JmapContactCardSetOutput>, BridgeError> {
        let account_id = session
            .account_for(JMAP_CONTACTS_CAPABILITY)
            .map_err(|err| err.to_string())?
            .to_string();
        let capabilities = vec![
            JMAP_CORE_CAPABILITY.to_string(),
            JMAP_CONTACTS_CAPABILITY.to_string(),
        ];
        let api_url = &session.api_url;
        let method = "ContactCard/set";
        let coroutine = jmap_set::<_, JmapContactCard, _, _>(
            IO,
            account_id,
            auth,
            api_url,
            method,
            capabilities,
            opts,
        );

        let out = match self.try_run(api_url, coroutine)? {
            Ok(out) => out,
            Err(JmapSetError::Method(JmapMethodError::StateMismatch { .. })) => return Ok(None),
            Err(err) => {
                sessions().forget(api_url);
                return Err(coroutine_error(&err));
            }
        };
        let item_errors = |errors: BTreeMap<String, Value>| {
            errors
                .into_iter()
                .map(|(key, error)| {
                    let error = from_value(error).unwrap_or(JmapContactCardSetItemError::Other {
                        type_name: String::new(),
                        description: None,
                    });
                    (key, error)
                })
                .collect()
        };

        Ok(Some(JmapContactCardSetOutput {
            new_state: out.new_state,
            created: out.created,
            updated: out.updated,
            destroyed: out.destroyed,
            not_created: item_errors(out.not_created),
            not_updated: item_errors(out.not_updated),
            not_destroyed: item_errors(out.not_destroyed),
        }))
    }

    /// Destroys the ContactCard `id`.
    pub fn delete_card(&mut self, id: &str) -> Result<(), BridgeError> {
        let auth = self.auth.authorization()?;
        let session = self.session()?;
        let api_url = session.api_url.clone();

        let args = JmapContactCardSetArgs {
            destroy: Some(vec![id.to_string()]),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_set(IO, &session, &auth, args);
        let out = self.run(&api_url, coroutine)?;

        if let Some(err) = out.not_destroyed.into_values().next() {
            return Err(format!("The server refused to delete the contact: {err}").into());
        }

        Ok(())
    }

    /// Adds and removes the ContactCard `id`'s addressBookIds in one
    /// patch, an added book to true, a removed one to null.
    pub fn update_card_books(
        &mut self,
        id: &str,
        add: &[String],
        remove: &[String],
    ) -> Result<(), BridgeError> {
        let auth = self.auth.authorization()?;
        let session = self.session()?;
        let api_url = session.api_url.clone();

        let mut patch = BTreeMap::new();
        for book in add {
            patch.insert(format!("addressBookIds/{book}"), Value::Bool(true));
        }
        for book in remove {
            patch.insert(format!("addressBookIds/{book}"), Value::Null);
        }

        let update = BTreeMap::from([(id.to_string(), JmapContactCardPatch(patch))]);
        let args = JmapContactCardSetArgs {
            update: Some(update),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_set(IO, &session, &auth, args);
        let out = self.run(&api_url, coroutine)?;

        if let Some(err) = out.not_updated.into_values().next() {
            return Err(format!("The server refused the address book change: {err}").into());
        }

        Ok(())
    }

    /// Pushes one round of changes as ContactCard/set calls, chunks of
    /// [`JMAP_SET_CHUNK`].
    ///
    /// Each change gets its outcome: a rejected object does not fail its
    /// round, and a destroy the server no longer finds has converged.
    ///
    /// An update is guarded by the account state its listing read
    /// ([`PushChange::since`]): the cards changed since are read first
    /// ([`JmapCalls::changed_since`]), and one among them is not written
    /// over but answered rejected, left pending for the next listing to
    /// merge (pimdir SYNC §5). So is one naming no state, or a state the
    /// server can no longer compute changes from. The set then names the
    /// state the changes ended at (`ifInState`): a card written between the
    /// two refuses it whole (`stateMismatch`), every change of the chunk
    /// answered rejected, pending for the next pass. Never the listing's
    /// state, which would refuse whatever changed since on the account.
    pub fn push_cards(
        &mut self,
        book_id: &str,
        changes: &[PushChange],
    ) -> Result<Vec<PushOutcome>, BridgeError> {
        let auth = self.auth.authorization()?;
        let session = self.session()?;

        let mut outcomes = Vec::with_capacity(changes.len());
        for chunk in changes.chunks(JMAP_SET_CHUNK) {
            let ChunkSet {
                create,
                create_refs,
                mut update,
                mut update_refs,
                destroy,
                destroy_refs,
                guards,
                rejected: unguarded,
            } = chunk_set(book_id, chunk)?;
            outcomes.extend(unguarded);

            let mut fresh = None;
            let mut guarded = false;
            for (since, ids) in guards {
                let changed = self.calls()?.changed_since(since)?;
                let guard = guard(ids, changed);
                for id in guard.rejected {
                    update.remove(&id);
                    if let Some(reference) = update_refs.remove(&id) {
                        let error = format!("Contact {id} changed on the server since {since}");
                        outcomes.push(rejected(reference, error, false));
                    }
                }
                guarded |= guard.kept;
                if let Some(state) = guard.state {
                    fresh = Some(state);
                }
            }
            if create.is_empty() && update.is_empty() && destroy.is_empty() {
                continue;
            }

            let if_in_state = fresh.filter(|_| guarded);
            let opts = JmapSetOptions {
                if_in_state: if_in_state.clone(),
                create: (!create.is_empty()).then_some(create),
                update: (!update.is_empty()).then_some(update),
                destroy: (!destroy.is_empty()).then_some(destroy),
            };
            let Some(out) = self.card_set(&session, &auth, opts)? else {
                let refs = create_refs
                    .into_values()
                    .chain(update_refs.into_values())
                    .chain(destroy_refs.into_values());
                outcomes.extend(mismatched(refs, &if_in_state.unwrap_or_default()));
                continue;
            };

            outcomes.extend(set_outcomes(create_refs, update_refs, destroy_refs, &out)?);
        }

        Ok(outcomes)
    }
}

/// The requests a contacts round sends over the session it read once: the
/// `ContactCard` state, one `ContactCard/query` page with its cards, named
/// cards, and one `ContactCard/changes` page.
impl<H: Host> JmapCalls<'_, '_, H> {
    /// The account's `ContactCard` state, what a delta lists from.
    fn card_state(&mut self) -> Result<String, BridgeError> {
        let opts = JmapContactCardGetOptions {
            ids: Some(Vec::new()),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_get(IO, &self.session, &self.auth, opts);
        Ok(self.jmap.run(&self.session.api_url, coroutine)?.new_state)
    }

    /// One page of the account's cards from `position`, `limit` at most.
    fn card_page(
        &mut self,
        position: u64,
        limit: u64,
    ) -> Result<JmapContactCardQueryOutput, BridgeError> {
        let opts = JmapContactCardQueryOptions {
            position: Some(position),
            limit: Some(limit),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_query(IO, &self.session, &self.auth, opts);
        self.jmap.run(&self.session.api_url, coroutine)
    }

    /// The cards named.
    fn cards(&mut self, ids: Vec<String>) -> Result<Vec<JmapContactCard>, BridgeError> {
        let opts = JmapContactCardGetOptions {
            ids: Some(ids),
            ..Default::default()
        };
        let coroutine = jmap_contact_card_get(IO, &self.session, &self.auth, opts);
        Ok(self.jmap.run(&self.session.api_url, coroutine)?.cards)
    }

    /// One page of changes since `state`; [`None`] when the server can no
    /// longer compute changes from it.
    fn card_changes(&mut self, state: &str) -> Result<Option<JmapChangesOutput>, BridgeError> {
        let opts = JmapContactCardChangesOptions::default();
        let coroutine = jmap_contact_card_changes(IO, &self.session, &self.auth, state, opts);
        self.jmap.run_changes(&self.session.api_url, coroutine)
    }

    /// The cards created, updated or destroyed since `state`, every page of
    /// `/changes` read, and the state they end at; [`None`] when the server
    /// can no longer compute changes from it.
    fn changed_since(
        &mut self,
        state: &str,
    ) -> Result<Option<(BTreeSet<String>, String)>, BridgeError> {
        let mut cursor = state.to_string();
        let mut changed = BTreeSet::new();

        loop {
            let Some(out) = self.card_changes(&cursor)? else {
                return Ok(None);
            };
            changed.extend(out.created);
            changed.extend(out.updated);
            changed.extend(out.destroyed);
            cursor = out.new_state;
            if !out.has_more_changes {
                return Ok(Some((changed, cursor)));
            }
        }
    }

    /// Lists the account's cards a page of `limit` at a time ([`paged`]),
    /// each once.
    ///
    /// Paged since RFC 8620 section 5.1 lets a server refuse a get of
    /// every card past its `maxObjectsInGet`.
    fn list_cards(&mut self, limit: u64) -> Result<(Vec<Card>, bool), BridgeError> {
        let (cards, complete) = paged(|position| {
            let out = self.card_page(position, limit)?;
            Ok((out.cards, out.total, out.position))
        })?;

        let mut named = BTreeMap::new();
        for card in cards {
            let card = to_card(card)?;
            named.insert(card.id.clone(), card);
        }
        Ok((named.into_values().collect(), complete))
    }

    /// Lists ContactCard changes since `since` (RFC 8620 `/changes`), whole,
    /// as [`jmap_card_round`] orders its steps, each one call.
    ///
    /// [`None`] when the server can no longer compute changes from the state.
    fn card_delta(
        &mut self,
        since: Option<&str>,
        limit: u64,
    ) -> Result<Option<CardDelta>, BridgeError> {
        let round = pin!(jmap_card_round(Io::new(), since.map(str::to_string), limit));
        let mut pump = Pump::<CardRoundStep, _, _>::new(round, ReadBufferNone::default());

        loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => {
                    let step = match request {
                        CardAsk::State => CardStep::State(self.card_state()),
                        CardAsk::List => CardStep::List(self.list_cards(limit)),
                        CardAsk::Changes(cursor) => CardStep::Changes(self.card_changes(&cursor)),
                        CardAsk::Get(ids) => CardStep::Cards(self.cards(ids)),
                    };
                    answer.reply(step);
                }
                PumpState::Complete(delta) => return delta,
            }
        }
    }
}

/// One step of a contacts round ([`jmap_card_round`]), which the driver
/// runs as one call of its own.
pub struct CardRoundStep;

impl Request for CardRoundStep {
    type Params = CardAsk;
    type Output<'a> = CardStep;
}

/// What a contacts round asks next.
#[derive(Debug, Eq, PartialEq)]
pub enum CardAsk {
    /// The account's `ContactCard` state.
    State,
    /// Every card of the account, a page at a time, and whether the
    /// listing is whole.
    List,
    /// One page of `ContactCard/changes` since this state.
    Changes(String),
    /// The cards named.
    Get(Vec<String>),
}

/// What a step of a contacts round answered.
pub enum CardStep {
    /// The account's state.
    State(Result<String, BridgeError>),
    /// Every card listed, and whether the listing is whole.
    List(Result<(Vec<Card>, bool), BridgeError>),
    /// One page of changes; [`None`] when the server can no longer compute
    /// changes from the state asked.
    Changes(Result<Option<JmapChangesOutput>, BridgeError>),
    /// The cards named.
    Cards(Result<Vec<JmapContactCard>, BridgeError>),
}

/// Asks the round's next step and hands back its answer.
async fn step(io: Io<CardRoundStep>, ask: CardAsk) -> CardStep {
    io.r#yield::<CardRoundStep, _, _>(ask, |step| step).await
}

/// The failure of a step answered by another's reply.
fn out_of_turn() -> BridgeError {
    "A contacts round step was answered out of turn".into()
}

/// A JMAP contacts round from `since` (RFC 8620 `/changes`), whole: the
/// app's own coroutine, each step one call its driver runs.
///
/// A first round reads the state before every card, so what changes while
/// it lists is the next delta's. A delta reads every page of changes, a
/// destroy winning over a create, then the changed cards `limit` to a get.
/// [`None`] when the server can no longer compute changes from the state.
async fn jmap_card_round(
    io: Io<CardRoundStep>,
    since: Option<String>,
    limit: u64,
) -> Result<Option<CardDelta>, BridgeError> {
    let Some(since) = since else {
        let CardStep::State(state) = step(io, CardAsk::State).await else {
            return Err(out_of_turn());
        };
        let state = state?;
        let CardStep::List(listed) = step(io, CardAsk::List).await else {
            return Err(out_of_turn());
        };
        let (changed, complete) = listed?;
        return Ok(Some(CardDelta {
            changed,
            vanished: Vec::new(),
            token: Some(state),
            complete,
        }));
    };

    let mut cursor = since;
    let mut changed_ids = BTreeSet::new();
    let mut vanished = BTreeSet::new();

    loop {
        let CardStep::Changes(out) = step(io, CardAsk::Changes(cursor.clone())).await else {
            return Err(out_of_turn());
        };
        let Some(out) = out? else {
            return Ok(None);
        };
        match fold_changes(&mut changed_ids, &mut vanished, out) {
            Folded::More(next) => cursor = next,
            Folded::Last(last) => {
                cursor = last;
                break;
            }
        }
    }

    // NOTE: a card created and destroyed within the window is in both
    // lists; the destroy wins.
    changed_ids.retain(|id| !vanished.contains(id));

    let ids: Vec<String> = changed_ids.into_iter().collect();
    let mut changed = Vec::with_capacity(ids.len());
    for chunk in ids.chunks(limit.max(1) as usize) {
        let CardStep::Cards(cards) = step(io, CardAsk::Get(chunk.to_vec())).await else {
            return Err(out_of_turn());
        };
        for card in cards? {
            changed.push(to_card(card)?);
        }
    }

    Ok(Some(CardDelta {
        changed,
        vanished: vanished.into_iter().collect(),
        token: Some(cursor),
        complete: false,
    }))
}

/// Where a page of changes leaves a delta.
#[derive(Debug, Eq, PartialEq)]
enum Folded {
    /// More changes follow from this state.
    More(String),
    /// The changes end at this state.
    Last(String),
}

/// Folds a page of `ContactCard/changes` into the ids changed and
/// vanished: a created or updated card changed, a destroyed one vanished.
fn fold_changes(
    changed: &mut BTreeSet<String>,
    vanished: &mut BTreeSet<String>,
    out: JmapChangesOutput,
) -> Folded {
    changed.extend(out.created);
    changed.extend(out.updated);
    vanished.extend(out.destroyed);
    match out.has_more_changes {
        true => Folded::More(out.new_state),
        false => Folded::Last(out.new_state),
    }
}

/// One chunk of a push, sorted into the `ContactCard/set` it sends.
struct ChunkSet<'a> {
    create: BTreeMap<String, JmapContactCard>,
    create_refs: BTreeMap<String, String>,
    update: BTreeMap<String, JmapContactCardPatch>,
    update_refs: BTreeMap<String, String>,
    destroy: Vec<String>,
    destroy_refs: BTreeMap<String, String>,
    /// The updates by the listing state they were read at.
    guards: BTreeMap<&'a str, Vec<String>>,
    /// The updates naming no listing state, rejected unsent.
    rejected: Vec<PushOutcome>,
}

/// Sorts a chunk of changes into the set it sends: creates filed in the
/// AddressBook `book_id`, updates as patches from their base and grouped
/// by the listing state they were read at, membership patches, destroys.
///
/// An update naming no listing state is rejected unsent: nothing proves
/// the card unchanged since it was read.
fn chunk_set<'a>(book_id: &str, chunk: &'a [PushChange]) -> Result<ChunkSet<'a>, BridgeError> {
    let mut set = ChunkSet {
        create: BTreeMap::new(),
        create_refs: BTreeMap::new(),
        update: BTreeMap::new(),
        update_refs: BTreeMap::new(),
        destroy: Vec::new(),
        destroy_refs: BTreeMap::new(),
        guards: BTreeMap::new(),
        rejected: Vec::new(),
    };

    for (index, change) in chunk.iter().enumerate() {
        match change.op.as_str() {
            "create" => {
                let vcard = required(&change.vcard, "create", "vcard")?;
                let key = format!("c{index}");
                set.create.insert(
                    key.clone(),
                    JmapContactCard {
                        address_book_ids: BTreeMap::from([(book_id.to_string(), true)]),
                        ..JmapContactCard::from_vcard(vcard).map_err(|err| err.to_string())?
                    },
                );
                set.create_refs.insert(key, change.reference.clone());
            }
            "update" => {
                let id = required(&change.id, "update", "id")?;
                let vcard = required(&change.vcard, "update", "vcard")?;
                let Some(since) = change.since.as_deref() else {
                    let error = format!("No listing state guards the update of {id}");
                    set.rejected
                        .push(rejected(change.reference.clone(), error, false));
                    continue;
                };
                set.guards.entry(since).or_default().push(id.to_string());
                let patch = JmapContactCard::update_from_vcard(vcard, change.base_vcard.as_deref())
                    .map_err(|err| err.to_string())?;
                set.update.insert(id.to_string(), patch);
                set.update_refs
                    .insert(id.to_string(), change.reference.clone());
            }
            "books" => {
                let id = required(&change.id, "books", "id")?;
                let mut patch = BTreeMap::new();
                for book in &change.add {
                    patch.insert(format!("addressBookIds/{book}"), Value::Bool(true));
                }
                for book in &change.remove {
                    patch.insert(format!("addressBookIds/{book}"), Value::Null);
                }
                set.update
                    .insert(id.to_string(), JmapContactCardPatch(patch));
                set.update_refs
                    .insert(id.to_string(), change.reference.clone());
            }
            "destroy" => {
                let id = required(&change.id, "destroy", "id")?;
                set.destroy.push(id.to_string());
                set.destroy_refs
                    .insert(id.to_string(), change.reference.clone());
            }
            op => return Err(format!("Unknown push op `{op}`").into()),
        }
    }

    Ok(set)
}

/// What the changes since a listing leave of the updates read at it.
#[derive(Debug, Eq, PartialEq)]
struct Guard {
    /// Whether an update was kept, so the set names the state the changes
    /// ended at.
    kept: bool,
    /// The updates of cards changed since, or of a listing the server can
    /// no longer compute changes from: never written.
    rejected: Vec<String>,
    /// The state the changes ended at.
    state: Option<String>,
}

/// Guards the updates `ids` read at a listing with what `changed` since
/// it, and the state they end at; [`None`] when the server can no longer
/// compute changes from the listing, which rejects them all.
fn guard(ids: Vec<String>, changed: Option<(BTreeSet<String>, String)>) -> Guard {
    let mut kept = false;
    let mut rejected = Vec::new();
    for id in ids {
        if let Some((changed, _)) = &changed
            && !changed.contains(&id)
        {
            kept = true;
            continue;
        }
        rejected.push(id);
    }
    Guard {
        kept,
        rejected,
        state: changed.map(|(_, state)| state),
    }
}

/// The outcomes of a set refused whole for a state the account moved past
/// (`stateMismatch`): every change of `refs` rejected, pending for the next
/// pass, never refused.
fn mismatched(refs: impl Iterator<Item = String>, state: &str) -> Vec<PushOutcome> {
    refs.map(|reference| {
        let error = format!("The contacts changed on the server since {state}");
        rejected(reference, error, false)
    })
    .collect()
}

/// The outcome of each change a `ContactCard/set` answered: a create by
/// the id the server gave, a change the server refused rejected, refused
/// as it stands when [`refuses`] says so, and a destroy of a card already
/// gone accepted.
fn set_outcomes(
    create_refs: BTreeMap<String, String>,
    update_refs: BTreeMap<String, String>,
    destroy_refs: BTreeMap<String, String>,
    out: &JmapContactCardSetOutput,
) -> Result<Vec<PushOutcome>, BridgeError> {
    let mut outcomes = Vec::new();
    for (key, reference) in create_refs {
        if let Some(err) = out.not_created.get(&key) {
            outcomes.push(rejected(reference, err.to_string(), refuses(err)));
        } else if let Some(id) = out.created.get(&key).and_then(|card| card.id.clone()) {
            outcomes.push(PushOutcome {
                reference,
                accepted: true,
                id: Some(id),
                ..Default::default()
            });
        } else {
            return Err("JMAP create response is missing the card id".into());
        }
    }
    for (id, reference) in update_refs {
        match out.not_updated.get(&id) {
            Some(err) => outcomes.push(rejected(reference, err.to_string(), refuses(err))),
            None => outcomes.push(PushOutcome {
                reference,
                accepted: true,
                ..Default::default()
            }),
        }
    }
    for (id, reference) in destroy_refs {
        match out.not_destroyed.get(&id) {
            // NOTE: NotFound means already gone upstream, so the destroy
            // converged.
            Some(JmapContactCardSetItemError::NotFound { .. }) | None => {
                outcomes.push(PushOutcome {
                    reference,
                    accepted: true,
                    ..Default::default()
                })
            }
            Some(err) => outcomes.push(rejected(reference, err.to_string(), refuses(err))),
        }
    }
    Ok(outcomes)
}

/// An io-jmap AddressBook as an [`Addressbook`], its URL the path of
/// [`jmap_collection_path`] the caller prefixes with the account base.
pub fn jmap_addressbook(session: &JmapSession, book: JmapAddressBook) -> Addressbook {
    let id = book.id.unwrap_or_default();

    Addressbook {
        name: book.name.clone().unwrap_or_else(|| id.clone()),
        url: jmap_collection_path(session, JMAP_CONTACTS_CAPABILITY, &id),
        id,
        description: book.description,
        color: None,
        role: default_role(book.is_default),
        writable: book.my_rights.may_write || !book.my_rights.may_read,
    }
}

/// A ContactCard as a [`Card`]: its id as id and uri, the JSON hash as
/// ETag, the addressBookIds as books.
pub fn to_card(card: JmapContactCard) -> Result<Card, String> {
    let etag = etag(&card);
    let vcard = card.to_vcard();
    let books = card
        .address_book_ids
        .iter()
        .filter(|(_, member)| **member)
        .map(|(id, _)| id.clone())
        .collect();
    let id = card
        .id
        .ok_or_else(|| "JMAP ContactCard is missing its id".to_string())?;

    Ok(Card {
        uri: id.clone(),
        id,
        etag,
        vcard,
        vcard_base64: None,
        books,
    })
}

/// Whether a `ContactCard/set` error refuses the change as it stands
/// (pimdir SYNC §4, RFC 8620 section 5.3), as the mail side reads an
/// `Email/set` one: never a card gone, a quota nor a rate limit.
fn refuses(err: &JmapContactCardSetItemError) -> bool {
    match err {
        JmapContactCardSetItemError::BlobNotFound { .. }
        | JmapContactCardSetItemError::Forbidden { .. }
        | JmapContactCardSetItemError::InvalidPatch { .. }
        | JmapContactCardSetItemError::InvalidProperties { .. } => true,
        JmapContactCardSetItemError::Other { type_name, .. } => {
            matches!(type_name.as_str(), "tooLarge" | "singleton")
        }
        JmapContactCardSetItemError::NotFound { .. }
        | JmapContactCardSetItemError::WillDestroy { .. } => false,
    }
}

#[cfg(test)]
mod tests {
    //! A contacts round driven by hand, each step answered in process, and
    //! the push's decisions over parsed set answers.

    use std::{
        collections::{BTreeMap, BTreeSet, VecDeque},
        pin::pin,
    };

    use io_free::{
        buffer::ReadBufferNone,
        io::Io,
        pump::{Pump, PumpState},
    };
    use io_jmap::{
        rfc8620::changes::JmapChangesOutput,
        rfc9610::contact_card::{
            JmapContactCard,
            set::{JmapContactCardSetItemError, JmapContactCardSetOutput},
        },
    };
    use serde_json::{Value, from_value, json};

    use crate::{
        contact::{
            Card, CardDelta,
            jmap::{
                CardAsk, CardRoundStep, CardStep, Folded, Guard, chunk_set, fold_changes, guard,
                jmap_card_round, mismatched, refuses, set_outcomes,
            },
            push::{PushChange, PushOutcome},
        },
        error::BridgeError,
    };

    /// Runs a contacts round from `since`, `limit` to a get, answering each
    /// step from `steps` in turn; answers the delta and every step asked.
    fn round(
        since: Option<&str>,
        limit: u64,
        steps: Vec<CardStep>,
    ) -> (Result<Option<CardDelta>, BridgeError>, Vec<CardAsk>) {
        let mut steps = VecDeque::from(steps);
        let mut asked = Vec::new();
        let coroutine = pin!(jmap_card_round(Io::new(), since.map(str::to_string), limit));
        let mut pump = Pump::<CardRoundStep, _, _>::new(coroutine, ReadBufferNone::default());
        loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => {
                    asked.push(request);
                    answer.reply(steps.pop_front().expect("a step left to answer"));
                }
                PumpState::Complete(delta) => return (delta, asked),
            }
        }
    }

    /// One JSContact card in the book `b1`.
    fn card(id: &str) -> JmapContactCard {
        from_value(json!({
            "id": id,
            "addressBookIds": { "b1": true },
            "@type": "Card",
            "version": "1.0",
            "uid": format!("urn:uuid:{id}"),
            "name": { "full": format!("Jane {id}") },
        }))
        .unwrap()
    }

    fn listed(id: &str) -> Card {
        Card {
            id: id.into(),
            uri: id.into(),
            etag: None,
            vcard: String::new(),
            vcard_base64: None,
            books: vec!["b1".into()],
        }
    }

    fn changes(state: &str, created: &[&str], destroyed: &[&str], more: bool) -> JmapChangesOutput {
        JmapChangesOutput {
            new_state: state.into(),
            has_more_changes: more,
            created: created.iter().map(|id| id.to_string()).collect(),
            updated: Vec::new(),
            destroyed: destroyed.iter().map(|id| id.to_string()).collect(),
        }
    }

    /// A first round reads the state before it lists every card, so what
    /// changes while it lists is the next delta's; the state read is the
    /// round's token, the listing's wholeness its completeness.
    #[test]
    fn a_first_round_reads_the_state_then_every_card_a_page_at_a_time() {
        let cards = vec![listed("k1"), listed("k2")];
        let steps = vec![
            CardStep::State(Ok("s1".into())),
            CardStep::List(Ok((cards, true))),
        ];

        let (delta, asked) = round(None, 1_000, steps);
        let delta = delta.unwrap().unwrap();

        assert_eq!(asked, [CardAsk::State, CardAsk::List]);
        assert_eq!(delta.changed.len(), 2);
        assert!(delta.vanished.is_empty());
        assert_eq!(delta.token.as_deref(), Some("s1"));
        assert!(delta.complete);

        let steps = vec![
            CardStep::State(Ok("s1".into())),
            CardStep::List(Ok((Vec::new(), false))),
        ];
        let (delta, _) = round(None, 1_000, steps);
        assert!(!delta.unwrap().unwrap().complete, "a capped listing");
    }

    /// A delta reads every page of changes, then the changed cards a chunk
    /// of `limit` at a time, the card destroyed in the window left out.
    #[test]
    fn a_delta_reads_its_changed_cards_a_chunk_at_a_time() {
        let steps = vec![
            CardStep::Changes(Ok(Some(changes("s2", &["k0", "k1", "k2"], &[], true)))),
            CardStep::Changes(Ok(Some(changes("s3", &["k3", "k4"], &["k2"], false)))),
            CardStep::Cards(Ok(vec![card("k0"), card("k1")])),
            CardStep::Cards(Ok(vec![card("k3"), card("k4")])),
        ];

        let (delta, asked) = round(Some("s1"), 2, steps);
        let delta = delta.unwrap().unwrap();

        let get = |ids: &[&str]| CardAsk::Get(ids.iter().map(|id| id.to_string()).collect());
        assert_eq!(
            asked,
            [
                CardAsk::Changes("s1".into()),
                CardAsk::Changes("s2".into()),
                get(&["k0", "k1"]),
                get(&["k3", "k4"]),
            ]
        );
        assert_eq!(delta.changed.len(), 4);
        assert_eq!(delta.vanished, ["k2"]);
        assert_eq!(delta.token.as_deref(), Some("s3"));
        assert!(!delta.complete);
    }

    /// A page of changes folds created and updated ids as changed and
    /// destroyed ones as vanished, and says where the next page starts.
    #[test]
    fn a_page_of_changes_folds_into_the_delta() {
        let mut changed = BTreeSet::new();
        let mut vanished = BTreeSet::new();
        let mut page = changes("s2", &["k1"], &["k2"], true);
        page.updated = vec!["k3".into()];

        assert_eq!(
            fold_changes(&mut changed, &mut vanished, page),
            Folded::More("s2".into())
        );
        assert_eq!(changed, BTreeSet::from(["k1".into(), "k3".into()]));
        assert_eq!(vanished, BTreeSet::from(["k2".into()]));

        let last = changes("s3", &[], &[], false);
        assert_eq!(
            fold_changes(&mut changed, &mut vanished, last),
            Folded::Last("s3".into())
        );
    }

    /// A state the server can no longer compute changes from answers no
    /// delta, so the caller asks for a first round; nothing more is asked.
    #[test]
    fn a_state_the_server_cannot_compute_from_asks_for_a_first_round() {
        let (delta, asked) = round(Some("s1"), 500, vec![CardStep::Changes(Ok(None))]);

        assert!(delta.unwrap().is_none());
        assert_eq!(asked, [CardAsk::Changes("s1".into())]);
    }

    /// A step failing fails the round where it stands.
    #[test]
    fn a_step_failing_fails_the_round() {
        let refused = BridgeError {
            message: "refused".into(),
            status: Some(401),
            ..Default::default()
        };
        let (delta, asked) = round(None, 500, vec![CardStep::State(Err(refused))]);

        let Err(err) = delta else {
            panic!("the round went through");
        };
        assert_eq!(err.status, Some(401));
        assert_eq!(asked, [CardAsk::State]);
    }

    fn told(outcomes: &[PushOutcome]) -> Vec<(&str, bool, bool)> {
        let mut told: Vec<_> = outcomes
            .iter()
            .map(|outcome| {
                (
                    outcome.reference.as_str(),
                    outcome.accepted,
                    outcome.refused,
                )
            })
            .collect();
        told.sort();
        told
    }

    fn refs(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(key, reference)| (key.to_string(), reference.to_string()))
            .collect()
    }

    /// A card JMAP refuses as it stands (`invalidProperties`) is answered
    /// refused, one over the account's quota is not, a created one is
    /// accepted under the id the server gave.
    #[test]
    fn a_card_refused_as_it_stands_is_told_refused() {
        let invalid: JmapContactCardSetItemError =
            from_value(json!({ "type": "invalidProperties", "properties": ["name"] })).unwrap();
        let quota = JmapContactCardSetItemError::Other {
            type_name: "overQuota".into(),
            description: None,
        };
        assert!(refuses(&invalid));
        assert!(!refuses(&quota));

        let out = JmapContactCardSetOutput {
            new_state: "s2".into(),
            created: BTreeMap::from([("c0".into(), card("k1"))]),
            updated: BTreeMap::new(),
            destroyed: Vec::new(),
            not_created: BTreeMap::from([("c1".into(), invalid), ("c2".into(), quota)]),
            not_updated: BTreeMap::new(),
            not_destroyed: BTreeMap::new(),
        };
        let creates = refs(&[("c0", "a"), ("c1", "b"), ("c2", "c")]);

        let outcomes = set_outcomes(creates, BTreeMap::new(), BTreeMap::new(), &out).unwrap();

        assert_eq!(
            told(&outcomes),
            [("a", true, false), ("b", false, true), ("c", false, false)]
        );
        let created = outcomes.iter().find(|o| o.reference == "a").unwrap();
        assert_eq!(created.id.as_deref(), Some("k1"));
    }

    /// A destroy the server finds nothing to destroy for converged; an
    /// update it did not refuse is accepted.
    #[test]
    fn a_destroy_of_a_card_already_gone_converges() {
        let out = JmapContactCardSetOutput {
            new_state: "s2".into(),
            created: BTreeMap::new(),
            updated: BTreeMap::new(),
            destroyed: Vec::new(),
            not_created: BTreeMap::new(),
            not_updated: BTreeMap::new(),
            not_destroyed: BTreeMap::from([(
                "k2".into(),
                JmapContactCardSetItemError::NotFound { description: None },
            )]),
        };
        let updates = refs(&[("k1", "jane")]);
        let destroys = refs(&[("k2", "joe")]);

        let outcomes = set_outcomes(BTreeMap::new(), updates, destroys, &out).unwrap();

        assert_eq!(
            told(&outcomes),
            [("jane", true, false), ("joe", true, false)]
        );
    }

    /// A vCard of the card `uid` named `name`.
    fn vcard(uid: &str, name: &str) -> String {
        format!("BEGIN:VCARD\r\nVERSION:4.0\r\nUID:{uid}\r\nFN:{name}\r\nEND:VCARD\r\n")
    }

    /// An update from the phone, read at the listing `since`.
    fn update(reference: &str, id: &str, base: &str, name: &str, since: Option<&str>) -> Value {
        json!({
            "ref": reference,
            "op": "update",
            "id": id,
            "vcard": vcard(id, name),
            "baseVcard": vcard(id, base),
            "since": since,
        })
    }

    /// A card the server edited between the listing and the push is not
    /// written over, rejected rather than refused; the other card of the
    /// listing is kept, the set guarded by the state the changes ended at.
    #[test]
    fn a_card_edited_on_the_server_since_the_listing_is_not_written_over() {
        let changes: Vec<PushChange> = from_value(json!([
            update("jane", "k1", "Jane", "Jane Phone", Some("s1")),
            update("joe", "k2", "Joe", "Joe Phone", Some("s1")),
        ]))
        .unwrap();
        let set = chunk_set("b1", &changes).unwrap();
        assert_eq!(
            set.guards,
            BTreeMap::from([("s1", vec!["k1".to_string(), "k2".to_string()])])
        );
        assert_eq!(set.update.len(), 2);

        let changed = (BTreeSet::from(["k1".to_string()]), "s9".to_string());
        let guarded = guard(vec!["k1".into(), "k2".into()], Some(changed));

        assert_eq!(
            guarded,
            Guard {
                kept: true,
                rejected: vec!["k1".into()],
                state: Some("s9".into()),
            }
        );
    }

    /// A set the account moved past before it landed (`stateMismatch`)
    /// writes nothing: each of its changes is rejected, pending, never
    /// refused.
    #[test]
    fn an_update_the_account_moved_past_before_the_set_is_not_written() {
        let outcomes = mismatched(["joe".to_string(), "jane".to_string()].into_iter(), "s9");

        assert_eq!(
            told(&outcomes),
            [("jane", false, false), ("joe", false, false)]
        );
        assert!(outcomes[0].error.as_deref().unwrap().contains("s9"));
    }

    /// An update naming no listing state, or one the server can no longer
    /// compute changes from, is not written: nothing proves the card
    /// unchanged since.
    #[test]
    fn an_update_nothing_proves_unchanged_is_not_written() {
        let changes: Vec<PushChange> = from_value(json!([
            update("joe", "k2", "Joe", "Joe Phone", None),
            update("jane", "k1", "Jane Server", "Jane Phone", Some("s0")),
        ]))
        .unwrap();
        let set = chunk_set("b1", &changes).unwrap();

        assert_eq!(told(&set.rejected), [("joe", false, false)]);
        assert!(!set.update.contains_key("k2"));

        let guarded = guard(vec!["k1".into()], None);
        assert_eq!(
            guarded,
            Guard {
                kept: false,
                rejected: vec!["k1".into()],
                state: None,
            }
        );
    }
}
