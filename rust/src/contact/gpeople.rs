//! # Google People
//!
//! The [`Gpeople`] backend: contact groups and connections as addressbooks
//! and cards, the batch verbs, group memberships and the sync-token round.

use core::future::Future;
use std::{collections::HashMap, pin::pin};

use io_free::io::Io;
use io_gpeople::v1::{
    rest::{
        contact_groups::{
            GpeopleContactGroup, GpeopleContactGroupType,
            list::{GpeopleContactGroupListParams, gpeople_contact_group_list},
            members::modify::gpeople_contact_group_member_modify,
        },
        people::{
            GpeoplePerson, GpeoplePersonField, GpeoplePersonResponse,
            batch_create_contacts::gpeople_contact_batch_create,
            batch_delete_contacts::gpeople_contact_batch_delete,
            connections::list::{
                GpeopleConnectionListParams, GpeopleConnectionListResponse, gpeople_connection_list,
            },
            create_contact::gpeople_contact_create,
            delete_contact::gpeople_contact_delete,
            get::gpeople_person_get,
            get_batch_get::gpeople_person_batch_get,
            update_contact::gpeople_contact_update,
            vcard::{GPEOPLE_PERSON_VCARD_FIELDS, GpeoplePersonVcard},
        },
    },
    send::{GPEOPLE_API_BASE, GpeopleSendError},
};
use io_http::coroutine::Http;
use log::{info, warn};

use crate::{
    client::{Auth, Client, Host, http::HttpWay},
    contact::{Addressbook, Card, CardDelta},
    error::{BridgeError, coroutine_error},
    offline::default_role,
};

/// The vocabulary token of every People coroutine.
const IO: Io<Http> = Io::new();

/// The person fields an update with no base replaces: every field the
/// vCard projection writes, the `clientData` stash included.
///
/// People-only fields stay out, so they survive the update untouched.
const MANAGED_FIELDS: &[GpeoplePersonField] = &[
    GpeoplePersonField::Addresses,
    GpeoplePersonField::Biographies,
    GpeoplePersonField::Birthdays,
    GpeoplePersonField::ClientData,
    GpeoplePersonField::EmailAddresses,
    GpeoplePersonField::ImClients,
    GpeoplePersonField::Names,
    GpeoplePersonField::Nicknames,
    GpeoplePersonField::Occupations,
    GpeoplePersonField::Organizations,
    GpeoplePersonField::PhoneNumbers,
    GpeoplePersonField::Relations,
    GpeoplePersonField::Urls,
];

/// How many contacts one people.batchCreateContacts call carries.
const GOOGLE_CREATE_CHUNK: usize = 200;

/// How many resource names one people.batchDeleteContacts call carries.
const GOOGLE_DELETE_CHUNK: usize = 500;

/// A Google account's People API, signed in to with an OAuth 2.0 token.
pub struct Gpeople<'c, H> {
    /// The client the requests go through.
    pub client: &'c mut Client<H>,
    /// The OAuth 2.0 access token.
    pub token: &'c str,
}

/// Google People contact verbs.
impl<H: Host> Gpeople<'_, H> {
    /// Lists the contact groups as addressbooks, myContacts first.
    ///
    /// Memberships are m:n labels, so a card can sit in several books.
    /// Doubles as the onboarding connection check. URLs are left empty
    /// for the caller to compose.
    pub fn list_addressbooks(&mut self) -> Result<Vec<Addressbook>, BridgeError> {
        let auth = Auth::bearer(self.token);

        let mut books = Vec::new();
        let mut page_token: Option<String> = None;
        loop {
            let params = GpeopleContactGroupListParams {
                page_token: page_token.as_deref(),
                ..Default::default()
            };
            let coroutine = gpeople_contact_group_list(IO, &auth, &[], &params);
            let page = self.run(coroutine)?;

            for book in page.contact_groups.into_iter().filter_map(google_book) {
                if book.role.is_empty() {
                    books.push(book);
                } else {
                    books.insert(0, book);
                }
            }

            match page.next_page_token {
                Some(next) => page_token = Some(next),
                None => break,
            }
        }

        Ok(books)
    }

    /// Lists the contact changes since `cursor`, bodies whole, all without one.
    ///
    /// [`None`] when Google expired the cursor or it is of another shape
    /// ([`SYNC_CHECKPOINT`]). The round is the account's whatever book
    /// asks: one sync token covers every contact group.
    pub fn sync_cards(&mut self, cursor: Option<&str>) -> Result<Option<CardDelta>, BridgeError> {
        let Ok(sync_token) = sync_token(cursor) else {
            info!("people checkpoint issued for another listing, listing in full");
            return Ok(None);
        };

        // NOTE: a sync token binds to its field mask, so every round asks the
        // same one.
        let fields = sync_fields();
        let mut delta = CardDelta {
            changed: Vec::new(),
            vanished: Vec::new(),
            token: None,
            complete: false,
        };
        let mut page_token: Option<String> = None;

        loop {
            let params = sync_params(sync_token, page_token.as_deref());
            let page = match self.connections(&fields, &params)? {
                Ok(page) => page,
                Err(err) if sync_token.is_some() && err.is_sync_token_expired() => {
                    info!("people sync token expired, listing in full");
                    return Ok(None);
                }
                Err(err) => return Err(coroutine_error(&err)),
            };

            match fold_page(&mut delta, page) {
                Some(next) => page_token = Some(next),
                None => return Ok(Some(delta)),
            }
        }
    }

    /// Reads the named contacts in order, [`GOOGLE_BATCH_GET_CHUNK`] to a
    /// `people:batchGet`.
    ///
    /// A contact Google no longer holds is left out; any other failure of
    /// one contact fails the read.
    pub fn read_cards(&mut self, ids: &[&str]) -> Result<Vec<Card>, BridgeError> {
        let mut cards = Vec::with_capacity(ids.len());
        for chunk in batch_names(ids) {
            let responses = self.batch_get(&chunk)?;
            cards.extend(batch_cards(&chunk, responses)?);
        }
        Ok(cards)
    }

    /// Creates the vCard as a contact, under the id the server assigns.
    pub fn create_card(&mut self, vcard: &str) -> Result<Card, BridgeError> {
        let person = written_person(vcard)?;
        let auth = Auth::bearer(self.token);

        let coroutine =
            gpeople_contact_create(IO, &auth, &person, GPEOPLE_PERSON_VCARD_FIELDS, &[]);
        Ok(google_card(self.run(coroutine)?))
    }

    /// Reads the People contact `id`, projected onto a vCard document.
    pub fn read_card(&mut self, id: &str) -> Result<Card, BridgeError> {
        Ok(google_card(self.read_person(&format!("people/{id}"))?))
    }

    /// Updates the contact `id`, masked to the fields changed since the
    /// base, else to those its vCard shows apart from the person read.
    ///
    /// A missing or refused etag reads the person again (People refuses a
    /// listing's), merged three ways against the base: a field both changed
    /// apart is a conflict (412), never written over.
    ///
    /// People replaces a masked field whole, so the update is the edit
    /// merged over the person read ([`GpeoplePerson::merge_unprojected`]):
    /// what the vCard cannot hold (a second organization, an HTML
    /// biography, a foreign `clientData` entry) is sent back as held. The
    /// etag guards the race between that read and the update. A field the
    /// vCard shows unchanged is never masked: an HTML biography the vCard
    /// does not hold would be erased.
    pub fn update_card(
        &mut self,
        id: &str,
        vcard: &str,
        base_vcard: Option<&str>,
        etag: Option<&str>,
    ) -> Result<Card, BridgeError> {
        let resource_name = format!("people/{id}");

        let mut edit = written_person(vcard)?;
        edit.resource_name = resource_name.clone();
        let base = base_vcard.map(projected_person).transpose()?;

        let changed = match &base {
            Some(base) => edit.changed_fields(base),
            None => MANAGED_FIELDS.to_vec(),
        };
        if changed.is_empty() {
            return Ok(Card {
                id: id.to_string(),
                uri: id.to_string(),
                etag: etag.map(str::to_string),
                vcard: vcard.to_string(),
                vcard_base64: None,
                books: Vec::new(),
            });
        }

        let mut etag = etag.map(str::to_string);
        for last in [false, true] {
            let read = self.read_person(&resource_name)?;
            let fields = match update_plan(id, &read, &edit, base.as_ref(), &changed, etag)? {
                UpdatePlan::Held => return Ok(google_card(read)),
                UpdatePlan::Send { fields, etag: sent } => {
                    etag = sent;
                    fields
                }
            };

            let mut person = edit.clone();
            person.merge_unprojected(&read, &fields);
            person.etag = etag.clone().unwrap_or_default();

            let auth = Auth::bearer(self.token);
            let coroutine = gpeople_contact_update(
                IO,
                &auth,
                &person,
                &fields,
                GPEOPLE_PERSON_VCARD_FIELDS,
                &[],
            );
            match self.run(coroutine) {
                Ok(updated) => return Ok(google_card(updated)),
                Err(err) => match after_refusal(&err, last) {
                    Refusal::Reread => etag = None,
                    Refusal::Conflict => return Err(changed_since_base(id)),
                    Refusal::Fail => return Err(err),
                },
            }
        }

        Err(changed_since_base(id))
    }

    /// Deletes the People contact `id`.
    pub fn delete_card(&mut self, id: &str) -> Result<(), BridgeError> {
        let auth = Auth::bearer(self.token);
        let resource_name = format!("people/{id}");
        let coroutine = gpeople_contact_delete(IO, &auth, &resource_name);
        self.run(coroutine)?;

        Ok(())
    }

    /// Creates the vCards as contacts, [`GOOGLE_CREATE_CHUNK`] a call,
    /// returned in input order.
    ///
    /// A create carries no correlation key: request order is the
    /// response's contract.
    pub fn create_cards(&mut self, vcards: &[String]) -> Result<Vec<Card>, BridgeError> {
        let auth = Auth::bearer(self.token);

        let persons = vcards
            .iter()
            .map(|vcard| written_person(vcard))
            .collect::<Result<Vec<_>, _>>()?;

        let mut cards = Vec::with_capacity(persons.len());
        for chunk in persons.chunks(GOOGLE_CREATE_CHUNK) {
            let coroutine =
                gpeople_contact_batch_create(IO, &auth, chunk, GPEOPLE_PERSON_VCARD_FIELDS, &[]);
            let response = self.run(coroutine)?;

            // NOTE: a count mismatch would misattribute server ids to
            // vCards, so abort rather than guess.
            if response.created_people.len() != chunk.len() {
                return Err(format!(
                    "Google batch create answered {} contacts for {}",
                    response.created_people.len(),
                    chunk.len()
                )
                .into());
            }
            for created in response.created_people {
                let person = created
                    .person
                    .ok_or("Google batch create answered a personless entry")?;
                cards.push(google_card(person));
            }
        }

        Ok(cards)
    }

    /// Deletes the contacts `ids`, [`GOOGLE_DELETE_CHUNK`] a call.
    pub fn delete_cards(&mut self, ids: &[String]) -> Result<(), BridgeError> {
        let auth = Auth::bearer(self.token);

        let names: Vec<String> = ids.iter().map(|id| format!("people/{id}")).collect();
        for chunk in names.chunks(GOOGLE_DELETE_CHUNK) {
            let coroutine = gpeople_contact_batch_delete(IO, &auth, chunk);
            self.run(coroutine)?;
        }

        Ok(())
    }

    /// Adds and removes the contact `id` from groups, one members:modify
    /// call per group.
    ///
    /// Adds go into user groups only; removal from the last group is
    /// rejected server-side.
    pub fn update_card_books(
        &mut self,
        id: &str,
        add: &[String],
        remove: &[String],
    ) -> Result<(), BridgeError> {
        let auth = Auth::bearer(self.token);
        let person = vec![format!("people/{id}")];

        for group in add {
            let group = format!("contactGroups/{group}");
            let coroutine = gpeople_contact_group_member_modify(IO, &auth, &group, &person, &[]);
            let out = self.run(coroutine)?;

            if !out.not_found_resource_names.is_empty() {
                return Err(format!(
                    "Google group member add rejected: {:?} not found",
                    out.not_found_resource_names
                )
                .into());
            }
        }

        for group in remove {
            let group = format!("contactGroups/{group}");
            let coroutine = gpeople_contact_group_member_modify(IO, &auth, &group, &[], &person);
            let out = self.run(coroutine)?;

            if !out
                .can_not_remove_last_contact_group_resource_names
                .is_empty()
            {
                return Err("Google refused to remove the contact from its last group".into());
            }
            if !out.not_found_resource_names.is_empty() {
                return Err(format!(
                    "Google group member removal rejected: {:?} not found",
                    out.not_found_resource_names
                )
                .into());
            }
        }

        Ok(())
    }
}

/// The People coroutine runner.
impl<H: Host> Gpeople<'_, H> {
    /// Runs a People coroutine to completion on the People API origin.
    fn run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, GpeopleSendError>>,
    ) -> Result<T, BridgeError> {
        self.try_run(coroutine)?
            .map_err(|err| coroutine_error(&err))
    }

    /// [`Self::run`] keeping People's own error, so a caller can
    /// tell its reasons apart (an expired sync token); the outer error
    /// is the transport's.
    fn try_run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<T, GpeopleSendError>>,
    ) -> Result<Result<T, GpeopleSendError>, BridgeError> {
        let coroutine = pin!(coroutine);
        self.client
            .http(HttpWay::fixed(GPEOPLE_API_BASE), coroutine)
    }
}

/// How many persons one `people.connections.list` page carries, the
/// API's ceiling.
const PEOPLE_PAGE_SIZE: u32 = 1000;

/// How many resource names one `people:batchGet` carries, the API's
/// ceiling.
const GOOGLE_BATCH_GET_CHUNK: usize = 200;

/// What a People checkpoint starts with: its sync token's request shape.
///
/// Google binds a token to every parameter of its listing, the field mask
/// included, so one of another shape starts the round over in full.
/// Bump it whenever [`sync_fields`] or [`PEOPLE_PAGE_SIZE`] change.
const SYNC_CHECKPOINT: &str = "v2:";

/// The field mask of a sync round: everything the vCard projection
/// reads, so the listing carries each body whole, plus the metadata
/// that flags a deleted person.
fn sync_fields() -> Vec<GpeoplePersonField> {
    GPEOPLE_PERSON_VCARD_FIELDS
        .iter()
        .copied()
        .chain([GpeoplePersonField::Metadata])
        .collect()
}

/// The two requests a People read sends: a page of
/// `people.connections.list`, and a `people:batchGet`.
impl<H: Host> Gpeople<'_, H> {
    /// Lists one page of connections; People's own error is kept, so an
    /// expired sync token can be told apart.
    fn connections(
        &mut self,
        fields: &[GpeoplePersonField],
        params: &GpeopleConnectionListParams<'_>,
    ) -> Result<Result<GpeopleConnectionListResponse, GpeopleSendError>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine = gpeople_connection_list(IO, &auth, fields, params);
        self.try_run(coroutine)
    }

    /// Reads one person, at an etag an update takes.
    fn read_person(&mut self, resource_name: &str) -> Result<GpeoplePerson, BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine =
            gpeople_person_get(IO, &auth, resource_name, GPEOPLE_PERSON_VCARD_FIELDS, &[]);
        self.run(coroutine)
    }

    /// Reads at most [`GOOGLE_BATCH_GET_CHUNK`] persons by resource name,
    /// everything the vCard projection reads.
    fn batch_get(&mut self, names: &[String]) -> Result<Vec<GpeoplePersonResponse>, BridgeError> {
        let auth = Auth::bearer(self.token);
        let coroutine =
            gpeople_person_batch_get(IO, &auth, names, GPEOPLE_PERSON_VCARD_FIELDS, &[]);
        Ok(self.run(coroutine)?.responses)
    }
}

/// What a People cursor starts a round from: its sync token stripped of
/// its [`SYNC_CHECKPOINT`] shape, none for a first round.
///
/// A cursor of another shape is no token this listing may send: the round
/// starts over in full ([`StartOver`]).
fn sync_token(cursor: Option<&str>) -> Result<Option<&str>, StartOver> {
    match cursor {
        None => Ok(None),
        Some(cursor) => cursor
            .strip_prefix(SYNC_CHECKPOINT)
            .map(Some)
            .ok_or(StartOver),
    }
}

/// A cursor naming no token of this listing's shape.
#[derive(Debug, Eq, PartialEq)]
struct StartOver;

/// One page of a sync round: [`PEOPLE_PAGE_SIZE`] persons from
/// `page_token`, the round's `sync_token` and the next one asked for.
fn sync_params<'a>(
    sync_token: Option<&'a str>,
    page_token: Option<&'a str>,
) -> GpeopleConnectionListParams<'a> {
    GpeopleConnectionListParams {
        page_size: Some(PEOPLE_PAGE_SIZE),
        page_token,
        request_sync_token: true,
        sync_token,
        ..Default::default()
    }
}

/// Folds a listing page into `delta`: a deleted person vanished, the others
/// changed, the sync token it issues as the checkpoint; answers the next
/// page's token, none on the last page.
fn fold_page(delta: &mut CardDelta, page: GpeopleConnectionListResponse) -> Option<String> {
    for person in page.connections {
        let deleted = person
            .metadata
            .as_ref()
            .and_then(|metadata| metadata.deleted)
            .unwrap_or(false);
        if deleted {
            delta.vanished.push(person.id().to_string());
        } else {
            delta.changed.push(google_card(person));
        }
    }

    if let Some(next) = page.next_sync_token {
        delta.token = Some(format!("{SYNC_CHECKPOINT}{next}"));
    }
    page.next_page_token
}

/// The resource names of `ids`, [`GOOGLE_BATCH_GET_CHUNK`] to a
/// `people:batchGet`.
fn batch_names(ids: &[&str]) -> Vec<Vec<String>> {
    let names: Vec<String> = ids.iter().map(|id| format!("people/{id}")).collect();
    names
        .chunks(GOOGLE_BATCH_GET_CHUNK)
        .map(<[String]>::to_vec)
        .collect()
}

/// The cards a `people:batchGet` of `names` answered, in their order.
///
/// A contact Google no longer holds is left out; any other failure of one
/// contact fails the read.
fn batch_cards(
    names: &[String],
    responses: Vec<GpeoplePersonResponse>,
) -> Result<Vec<Card>, BridgeError> {
    let mut read: HashMap<String, GpeoplePerson> = HashMap::with_capacity(names.len());
    for response in responses {
        let name = response.requested_resource_name.clone();
        match response.person {
            Some(person) => {
                let name = name.unwrap_or_else(|| person.resource_name.clone());
                read.insert(name, person);
            }
            // NOTE: google.rpc.Code 5 is NOT_FOUND.
            None if response.http_status_code == Some(404)
                || response.status.as_ref().and_then(|status| status.code) == Some(5) => {}
            None => {
                let message = response
                    .status
                    .and_then(|status| status.message)
                    .unwrap_or_else(|| "no person and no reason".to_string());
                let name = name.unwrap_or_default();
                return Err(format!("People batch read of {name} failed: {message}").into());
            }
        }
    }

    Ok(names
        .iter()
        .filter_map(|name| read.remove(name))
        .map(google_card)
        .collect())
}

/// What an update of a person sends once it is read.
#[derive(Debug, Eq, PartialEq)]
enum UpdatePlan {
    /// People holds the edit already: the read is the answer.
    Held,
    /// These fields of the edit, under this etag.
    Send {
        fields: Vec<GpeoplePersonField>,
        etag: Option<String>,
    },
}

/// What an update of `edit` sends over `read`, its fields `changed` since
/// `base` and its `etag`, none once People refused one.
///
/// With no etag the update is merged three ways against the base and goes
/// under the read's: a field both changed apart is a conflict (412). With
/// no base, only the fields the edit shows apart from the read are masked.
fn update_plan(
    id: &str,
    read: &GpeoplePerson,
    edit: &GpeoplePerson,
    base: Option<&GpeoplePerson>,
    changed: &[GpeoplePersonField],
    etag: Option<String>,
) -> Result<UpdatePlan, BridgeError> {
    let (fields, etag) = match (etag, base) {
        (None, base) => {
            let fields =
                merged_fields(read, edit, base, changed)?.ok_or_else(|| changed_since_base(id))?;
            (fields, Some(read.etag.clone()))
        }
        (Some(etag), None) => {
            let fields = projected_person(&read.to_vcard())?.changed_fields(edit);
            (fields, Some(etag))
        }
        (Some(etag), Some(_)) => (changed.to_vec(), Some(etag)),
    };
    match fields.is_empty() {
        true => Ok(UpdatePlan::Held),
        false => Ok(UpdatePlan::Send { fields, etag }),
    }
}

/// What an update refused with `err` does next.
#[derive(Debug, Eq, PartialEq)]
enum Refusal {
    /// Read the person again and send under its etag.
    Reread,
    /// Refuse the edit as changed apart since its base (412).
    Conflict,
    /// Fail with the refusal.
    Fail,
}

/// What an update refused with `err` does next: a stale etag reads the
/// person again once, then is a conflict; any other refusal fails.
fn after_refusal(err: &BridgeError, last: bool) -> Refusal {
    match (is_stale_etag(err), last) {
        (true, false) => Refusal::Reread,
        (true, true) => Refusal::Conflict,
        (false, _) => Refusal::Fail,
    }
}

/// The fields an update still sends over `held`, [`None`] on a collision.
fn merged_fields(
    held: &GpeoplePerson,
    edit: &GpeoplePerson,
    base: Option<&GpeoplePerson>,
    changed: &[GpeoplePersonField],
) -> Result<Option<Vec<GpeoplePersonField>>, BridgeError> {
    // NOTE: through the projection, so the metadata People adds reads equal.
    let held = projected_person(&held.to_vcard())?;
    let apart = held.changed_fields(edit);
    let moved = match base {
        Some(base) => held.changed_fields(base),
        None => MANAGED_FIELDS.to_vec(),
    };

    let mut fields = Vec::new();
    for field in changed {
        if !apart.contains(field) {
            continue;
        }
        if moved.contains(field) {
            return Ok(None);
        }
        fields.push(*field);
    }
    Ok(Some(fields))
}

/// The person a vCard projects onto, for a comparison.
fn projected_person(vcard: &str) -> Result<GpeoplePerson, BridgeError> {
    Ok(GpeoplePerson::from_vcard(vcard)?.person)
}

/// The person a vCard writes, saying which properties People cannot hold.
fn written_person(vcard: &str) -> Result<GpeoplePerson, BridgeError> {
    let GpeoplePersonVcard { person, dropped } = GpeoplePerson::from_vcard(vcard)?;
    if !dropped.is_empty() {
        let names = dropped.join(", ");
        warn!("contact written without its properties over 8 KiB: {names}");
    }
    Ok(person)
}

/// Whether People refused an update for its etag.
fn is_stale_etag(err: &BridgeError) -> bool {
    err.status == Some(400) && err.message.to_ascii_lowercase().contains("etag")
}

/// The conflict of an edit of `id` changed apart on People since its base.
fn changed_since_base(id: &str) -> BridgeError {
    BridgeError {
        message: format!("People contact {id} changed since the base of its edit"),
        status: Some(412),
        ..Default::default()
    }
}

/// An io-gpeople person as a [`Card`]: the person id as id and uri, the
/// group memberships as books.
fn google_card(person: GpeoplePerson) -> Card {
    let vcard = person.to_vcard();
    let id = person.id().to_string();
    let books = person
        .memberships
        .iter()
        .filter_map(|membership| membership.contact_group_membership.as_ref())
        .filter_map(|group| {
            group
                .contact_group_resource_name
                .as_deref()
                .map(|name| name.strip_prefix("contactGroups/").unwrap_or(name))
                .or(group.contact_group_id.as_deref())
        })
        .map(str::to_string)
        .collect();

    Card {
        uri: id.clone(),
        id,
        etag: (!person.etag.is_empty()).then_some(person.etag),
        vcard,
        vcard_base64: None,
        books,
    }
}

/// An io-gpeople contact group as an [`Addressbook`].
///
/// [`None`] for a deleted group and system groups but myContacts, which
/// every contact belongs to and a create lands in: the default book.
fn google_book(group: GpeopleContactGroup) -> Option<Addressbook> {
    if group.metadata.as_ref().and_then(|m| m.deleted) == Some(true) {
        return None;
    }

    let id = group
        .resource_name
        .strip_prefix("contactGroups/")
        .unwrap_or(&group.resource_name)
        .to_string();
    if id.is_empty() {
        return None;
    }

    let default = id == "myContacts";
    if !default && group.group_type != Some(GpeopleContactGroupType::UserContactGroup) {
        return None;
    }

    let name = if default {
        "Contacts".to_string()
    } else {
        group
            .name
            .or(group.formatted_name)
            .unwrap_or_else(|| id.clone())
    };

    Some(Addressbook {
        id,
        name,
        url: String::new(),
        description: None,
        color: None,
        role: default_role(default),
        writable: true,
    })
}

#[cfg(test)]
mod tests {
    //! The People decisions over parsed pages and persons: a sync round's
    //! cursor, pages and fold, a body read's batches, and an update's plan
    //! and its answer to a refusal.

    use io_gpeople::v1::{
        rest::people::{GpeoplePerson, GpeoplePersonField, GpeoplePersonResponse, GpeopleStatus},
        send::{GpeopleApiError, GpeopleSendError},
    };
    use serde_json::{Value, from_value, json};

    use crate::{
        contact::{
            CardDelta,
            gpeople::{
                PEOPLE_PAGE_SIZE, Refusal, StartOver, UpdatePlan, after_refusal, batch_cards,
                batch_names, fold_page, google_book, google_card, merged_fields, projected_person,
                sync_params, sync_token, update_plan,
            },
        },
        error::{BridgeError, coroutine_error},
    };

    fn person(id: &str) -> Value {
        json!({
            "resourceName": format!("people/{id}"),
            "etag": format!("e-{id}"),
            "names": [{"displayName": format!("Jane {id}"), "givenName": "Jane", "familyName": id}],
            "memberships": [{
                "contactGroupMembership": {"contactGroupResourceName": "contactGroups/myContacts"},
            }],
        })
    }

    fn deleted(id: &str) -> Value {
        json!({
            "resourceName": format!("people/{id}"),
            "etag": format!("e-{id}"),
            "metadata": {"deleted": true},
        })
    }

    fn empty_delta() -> CardDelta {
        CardDelta {
            changed: Vec::new(),
            vanished: Vec::new(),
            token: None,
            complete: false,
        }
    }

    fn page(persons: Vec<Value>, next_page: Option<&str>, next_sync: Option<&str>) -> Value {
        json!({
            "connections": persons,
            "nextPageToken": next_page,
            "nextSyncToken": next_sync,
        })
    }

    /// A full round asks pages of 1,000 with a sync token requested, and
    /// folds each person into a card, the last page's token shaped as the
    /// checkpoint.
    #[test]
    fn a_full_round_walks_the_account_a_thousand_a_page() {
        let params = sync_params(None, Some("1000"));
        assert_eq!(params.page_size, Some(1_000));
        assert_eq!(PEOPLE_PAGE_SIZE, 1_000);
        assert_eq!(params.page_token, Some("1000"));
        assert!(params.request_sync_token);
        assert_eq!(params.sync_token, None);

        let mut delta = empty_delta();
        let first = page(vec![person("c0"), person("c1")], Some("2"), None);
        let next = fold_page(&mut delta, from_value(first).unwrap());
        assert_eq!(next.as_deref(), Some("2"));
        assert_eq!(delta.token, None);

        let last = page(vec![person("c2")], None, Some("token-2"));
        assert_eq!(fold_page(&mut delta, from_value(last).unwrap()), None);

        assert_eq!(delta.changed.len(), 3);
        assert_eq!(delta.token.as_deref(), Some("v2:token-2"));
        assert!(delta.changed[0].vcard.contains("Jane c0"));
        assert_eq!(delta.changed[0].books, ["myContacts"]);
    }

    /// A delta round sends the bare token, and a deleted person vanishes.
    #[test]
    fn a_delta_round_sends_the_token_alone() {
        let token = sync_token(Some("v2:token-1")).unwrap();
        assert_eq!(token, Some("token-1"));
        assert_eq!(sync_params(token, None).sync_token, Some("token-1"));

        let mut delta = empty_delta();
        let changes = page(vec![person("c1"), deleted("c2")], None, Some("token-2"));
        assert_eq!(fold_page(&mut delta, from_value(changes).unwrap()), None);

        assert_eq!(delta.changed.len(), 1);
        assert_eq!(delta.changed[0].id, "c1");
        assert_eq!(delta.vanished, ["c2"]);
        assert_eq!(delta.token.as_deref(), Some("v2:token-2"));
    }

    /// A cursor without this listing's shape starts over before any
    /// request; no cursor is a first round.
    #[test]
    fn a_token_of_another_shape_starts_over_unsent() {
        assert_eq!(sync_token(Some("token-1")), Err(StartOver));
        assert_eq!(sync_token(None), Ok(None));
    }

    /// A refusal other than an expired token crosses with its status, so
    /// the round fails rather than starting over.
    #[test]
    fn another_refusal_fails_the_round() {
        let body = br#"{"error": {"code": 400, "message": "Invalid personFields mask", "status": "INVALID_ARGUMENT"}}"#;
        let refused = GpeopleSendError::Api(Box::new(GpeopleApiError::parse(400, body)));
        assert!(!refused.is_sync_token_expired());

        let err = coroutine_error(&refused);
        assert_eq!(err.status, Some(400));
    }

    /// A body read goes 200 names to a `people:batchGet`, keeps the order
    /// asked, and leaves out a contact Google no longer finds.
    #[test]
    fn a_body_read_goes_two_hundred_to_a_batch() {
        let ids: Vec<String> = (0..450).map(|index| format!("c{index}")).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let batches = batch_names(&ids);
        let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
        assert_eq!(sizes, [200, 200, 50]);
        assert_eq!(batches[0][0], "people/c0");
        assert_eq!(batches[2][49], "people/c449");

        let names: Vec<String> = ["c2", "c7", "c1"].map(|id| format!("people/{id}")).into();
        let responses = vec![
            GpeoplePersonResponse {
                requested_resource_name: Some("people/c1".into()),
                person: Some(from_value(person("c1")).unwrap()),
                http_status_code: Some(200),
                ..Default::default()
            },
            GpeoplePersonResponse {
                requested_resource_name: Some("people/c7".into()),
                status: Some(GpeopleStatus {
                    code: Some(5),
                    message: Some("Requested entity was not found.".into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            GpeoplePersonResponse {
                requested_resource_name: Some("people/c2".into()),
                person: Some(from_value(person("c2")).unwrap()),
                http_status_code: Some(200),
                ..Default::default()
            },
        ];

        let cards = batch_cards(&names, responses).unwrap();
        let ids: Vec<&str> = cards.iter().map(|card| card.id.as_str()).collect();
        assert_eq!(ids, ["c2", "c1"]);
        assert!(cards[0].vcard.contains("Jane c2"));
    }

    /// A person answered with a failure other than not found fails the
    /// whole read, naming the person.
    #[test]
    fn a_body_read_fails_on_anything_but_not_found() {
        let names = vec!["people/c1".to_string()];
        let responses = vec![GpeoplePersonResponse {
            requested_resource_name: Some("people/c1".into()),
            status: Some(GpeopleStatus {
                code: Some(7),
                message: Some("The caller does not have permission".into()),
                ..Default::default()
            }),
            ..Default::default()
        }];

        let Err(err) = batch_cards(&names, responses) else {
            panic!("the read went through");
        };
        assert!(err.message.contains("people/c1"));
    }

    /// A person as People answers it, with a phone when one is given.
    fn named(name: &str, phone: Option<&str>) -> Value {
        let mut person = json!({
            "resourceName": "people/c1",
            "etag": "e-1",
            "names": [{"displayName": name, "unstructuredName": name}],
        });
        if let Some(phone) = phone {
            person["phoneNumbers"] = json!([{"value": phone}]);
        }
        person
    }

    /// The person People holds, as the update reads it.
    fn held(person: Value) -> GpeoplePerson {
        from_value(person).unwrap()
    }

    /// The person an edit writes, as the update takes it from its vCard.
    fn written(person: &Value) -> GpeoplePerson {
        let vcard = google_card(from_value(person.clone()).unwrap()).vcard;
        projected_person(&vcard).unwrap()
    }

    /// The fields an edit changed since its base.
    fn changed(edit: &GpeoplePerson, base: &GpeoplePerson) -> Vec<GpeoplePersonField> {
        edit.changed_fields(base)
    }

    fn stale() -> BridgeError {
        BridgeError {
            message: "People API returned HTTP 400: Request person.etag is different than the \
                      current person.etag. Clear local cache and get the latest person."
                .into(),
            status: Some(400),
            ..Default::default()
        }
    }

    /// A listing's etag refused, the person is read again once and the
    /// edit goes under the read's; refused again, it is a conflict; any
    /// other refusal fails the update.
    #[test]
    fn a_listing_etag_is_read_again_and_the_edit_sent_under_it() {
        assert_eq!(after_refusal(&stale(), false), Refusal::Reread);
        assert_eq!(after_refusal(&stale(), true), Refusal::Conflict);

        let other = BridgeError {
            message: "People API returned HTTP 400: Invalid personFields mask".into(),
            status: Some(400),
            ..Default::default()
        };
        assert_eq!(after_refusal(&other, false), Refusal::Fail);

        let base = written(&named("Jane", None));
        let edit = written(&named("Jane Edit", None));
        let changed = changed(&edit, &base);
        let listed = Some("l-1".to_string());
        let first = update_plan(
            "c1",
            &held(named("Jane", None)),
            &edit,
            Some(&base),
            &changed,
            listed,
        );
        assert_eq!(
            first.unwrap(),
            UpdatePlan::Send {
                fields: vec![GpeoplePersonField::Names],
                etag: Some("l-1".into()),
            }
        );

        let again = update_plan(
            "c1",
            &held(named("Jane", None)),
            &edit,
            Some(&base),
            &changed,
            None,
        );
        assert_eq!(
            again.unwrap(),
            UpdatePlan::Send {
                fields: vec![GpeoplePersonField::Names],
                etag: Some("e-1".into()),
            }
        );
    }

    /// An edit made elsewhere of the same field since the base is a
    /// collision, never written over.
    #[test]
    fn an_edit_made_elsewhere_since_the_base_is_never_written_over() {
        let base = written(&named("Jane", None));
        let edit = written(&named("Jane Edit", None));
        let remote = held(named("Jane Remote", None));
        let changed = changed(&edit, &base);

        assert_eq!(
            merged_fields(&remote, &edit, Some(&base), &changed).unwrap(),
            None
        );
    }

    /// With no etag, the read guards the update: a collision is refused as
    /// a conflict (412) before anything is sent.
    #[test]
    fn an_update_with_no_etag_is_guarded_by_its_read() {
        let base = written(&named("Jane", None));
        let edit = written(&named("Jane Edit", None));
        let remote = held(named("Jane Remote", None));
        let changed = changed(&edit, &base);

        let Err(err) = update_plan("c1", &remote, &edit, Some(&base), &changed, None) else {
            panic!("the edit was written over Jane Remote");
        };
        assert_eq!(err.status, Some(412));
    }

    /// An edit made elsewhere of another field merges: only the edit's own
    /// field is masked.
    #[test]
    fn an_edit_elsewhere_of_another_field_merges() {
        let base = written(&named("Jane", None));
        let edit = written(&named("Jane Edit", None));
        let remote = held(named("Jane", Some("+2")));
        let changed = changed(&edit, &base);

        assert_eq!(
            merged_fields(&remote, &edit, Some(&base), &changed).unwrap(),
            Some(vec![GpeoplePersonField::Names])
        );
    }

    /// Jane at People with what her vCard cannot hold: a location on her
    /// first organization, a second one, an HTML biography.
    fn rich(phone: &str, title: &str) -> Value {
        let mut person = named("Jane", Some(phone));
        person["organizations"] = json!([
            {"name": "Acme", "title": title, "location": "Paris"},
            {"name": "Beta"},
        ]);
        person["biographies"] = json!([{"value": "<b>Hi</b>", "contentType": "TEXT_HTML"}]);
        person
    }

    /// An update with no base masks only the fields its vCard shows apart
    /// from the person read, so what the vCard cannot hold is never
    /// masked, under the etag it was given.
    #[test]
    fn an_update_with_no_base_keeps_what_the_card_cannot_hold() {
        let edit = written(&rich("+2", "Eng"));
        let every = edit.changed_fields(&GpeoplePerson::default());

        let plan = update_plan(
            "c1",
            &held(rich("+1", "Eng")),
            &edit,
            None,
            &every,
            Some("e-1".into()),
        )
        .unwrap();
        assert_eq!(
            plan,
            UpdatePlan::Send {
                fields: vec![GpeoplePersonField::PhoneNumbers],
                etag: Some("e-1".into()),
            }
        );
    }

    /// Read again after a refused etag, a person already holding the edit
    /// is the answer: nothing is sent again.
    #[test]
    fn an_edit_the_server_holds_already_is_not_sent_again() {
        let edit = named("Jane Edit", None);
        let base = written(&named("Jane", None));
        let written_edit = written(&edit);
        let changed = changed(&written_edit, &base);

        let plan = update_plan(
            "c1",
            &held(edit),
            &written_edit,
            Some(&base),
            &changed,
            None,
        )
        .unwrap();
        assert_eq!(plan, UpdatePlan::Held);
    }

    /// myContacts is the default book, and a user group a book beside it;
    /// the other system groups are no book at all.
    #[test]
    fn my_contacts_is_the_default_book() {
        let listed = |group: Value| google_book(from_value(group).unwrap());

        let contacts = listed(json!({
            "resourceName": "contactGroups/myContacts", "groupType": "SYSTEM_CONTACT_GROUP",
        }))
        .unwrap();
        let friends = listed(json!({
            "resourceName": "contactGroups/abc", "groupType": "USER_CONTACT_GROUP",
            "name": "Friends",
        }))
        .unwrap();
        let starred = listed(json!({
            "resourceName": "contactGroups/starred", "groupType": "SYSTEM_CONTACT_GROUP",
        }));

        assert_eq!(contacts.role, "default");
        assert!(contacts.writable);
        assert_eq!(friends.role, "");
        assert_eq!(friends.name, "Friends");
        assert!(starred.is_none());
    }
}
