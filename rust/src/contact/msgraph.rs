//! # Microsoft Graph contacts
//!
//! The contact verbs of the [`Msgraph`] backend: contact folders and
//! contacts as addressbooks and cards, the $batch push and the delta round.
//!
//! A delta row carries no body (a delta query cannot `$expand` the stash),
//! so a round reads what changed 20 to a `$batch` ([`Msgraph::read_cards`]).
//! A request the batch could not serve goes again alone, where the
//! transport rides out throttling; a contact gone since is left out.

use core::future::Future;
use std::collections::{BTreeMap, VecDeque};

use io_msgraph::v1::{
    rest::{
        batch::MsgraphBatchResponse,
        users::{
            contact_folders::{
                MsgraphContactFolder,
                child_folders::msgraph_contact_child_folder_list,
                list::{MsgraphContactFolderListResponse, msgraph_contact_folder_list},
            },
            contacts::{
                MsgraphContact,
                create::msgraph_contact_create,
                delete::msgraph_contact_delete,
                delta::{MsgraphContactDeltaResponse, msgraph_contact_delta},
                get::msgraph_contact_get,
                list::{
                    MsgraphContactListParams, MsgraphContactListResponse, msgraph_contact_list,
                },
                update::msgraph_contact_update,
                vcard::MSGRAPH_CONTACT_STASH_EXPAND,
            },
        },
    },
    send::{MSGRAPH_API_BASE, MsgraphRequest, MsgraphSendError, MsgraphSendOutput, msgraph_send},
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

use crate::{
    client::{
        Host,
        msgraph::{IO, Msgraph, alone, batched, graph_url, parse_graph_url},
    },
    contact::{
        Addressbook, Card, CardDelta,
        push::{PushChange, PushOutcome, rejected, required},
    },
    error::{BridgeError, chain, coroutine_error, graph_refuses},
    offline::default_role,
};

/// How many inner requests one Graph $batch call carries (the
/// endpoint's hard limit).
const GRAPH_BATCH_CHUNK: usize = 20;

/// Graph contact folder and contact verbs.
impl<H: Host> Msgraph<'_, H> {
    /// Lists the contact folders as addressbooks, the default Contacts
    /// folder first ([`graph_default_book`]), then every folder at every
    /// depth, each level after the one above it.
    ///
    /// A book is keyed by its folder's id, never by its name. URLs are left
    /// empty for the caller, which alone knows the account.
    pub fn list_addressbooks(&mut self) -> Result<Vec<Addressbook>, BridgeError> {
        let auth = self.auth();

        folder_books(|parent| {
            let params = Default::default();
            let page = match parent {
                None => {
                    let coroutine = msgraph_contact_folder_list(IO, &auth, "me", &params);
                    self.run(coroutine)?
                }
                Some(id) => {
                    let coroutine = msgraph_contact_child_folder_list(IO, &auth, "me", id, &params);
                    self.run(coroutine)?
                }
            };
            self.contact_folder_pages(&auth, page)
        })
    }

    /// Every folder of a contact folder listing, following its next links.
    fn contact_folder_pages(
        &mut self,
        auth: &SecretString,
        mut page: MsgraphContactFolderListResponse,
    ) -> Result<Vec<MsgraphContactFolder>, BridgeError> {
        let mut folders = Vec::new();

        loop {
            folders.extend(page.value);
            match page.next_link {
                Some(next) => {
                    let url = parse_graph_url(&next)?;
                    let request = MsgraphRequest::get(auth, url);
                    page = self.run(msgraph_send::<_, MsgraphContactFolderListResponse>(
                        IO, request,
                    ))?;
                }
                None => break,
            }
        }

        Ok(folders)
    }

    /// Lists the contacts of the folder, an empty id naming the default
    /// Contacts folder.
    pub fn list_cards(&mut self, folder: &str) -> Result<Vec<Card>, BridgeError> {
        let auth = self.auth();
        let folder = (!folder.is_empty()).then_some(folder);

        let params = MsgraphContactListParams {
            top: Some(100),
            expand: Some(MSGRAPH_CONTACT_STASH_EXPAND),
            ..Default::default()
        };
        let coroutine = msgraph_contact_list(IO, &auth, "me", folder, &params, None);
        let mut page = self.run(coroutine)?;

        let mut cards = Vec::new();
        loop {
            cards.extend(page.value.into_iter().map(graph_card));

            match page.next_link {
                Some(next) => {
                    let url = parse_graph_url(&next)?;
                    let request = MsgraphRequest::get(&auth, url);
                    page = self.run(msgraph_send::<_, MsgraphContactListResponse>(IO, request))?;
                }
                None => break,
            }
        }

        Ok(cards)
    }

    /// Creates the vCard as a contact in the folder (empty id for the
    /// default one), under the id Graph assigns.
    pub fn create_card(&mut self, folder: &str, vcard: &str) -> Result<Card, BridgeError> {
        let contact = MsgraphContact::create_from_vcard(vcard)?;
        let auth = self.auth();
        let folder = (!folder.is_empty()).then_some(folder);

        let coroutine = msgraph_contact_create(IO, &auth, "me", folder, &contact);
        let mut created = self.run(coroutine)?;

        // NOTE: create responses cannot $expand, so the stash just sent
        // is re-attached before projecting the card.
        created.single_value_extended_properties =
            MsgraphContact::from_vcard(vcard)?.single_value_extended_properties;
        Ok(graph_card(created))
    }

    /// Reads the Graph contact `id` as a vCard.
    pub fn read_card(&mut self, id: &str) -> Result<Card, BridgeError> {
        let auth = self.auth();
        let expand = Some(MSGRAPH_CONTACT_STASH_EXPAND);
        let coroutine = msgraph_contact_get(IO, &auth, "me", id, expand);
        Ok(graph_card(self.run(coroutine)?))
    }

    /// Reads the named contacts in order, 20 to a `$batch`, a reply the
    /// batch could not serve sent again alone.
    ///
    /// A contact Graph no longer holds (404) is left out; any other
    /// failure fails the read.
    pub fn read_cards(&mut self, ids: &[&str]) -> Result<Vec<Card>, BridgeError> {
        let urls = ids
            .iter()
            .map(|id| contact_url(id))
            .collect::<Result<Vec<_>, _>>()?;

        let replies = batched(|requests| self.batch(requests), &urls)?;
        let mut cards = Vec::with_capacity(ids.len());
        for (id, reply) in ids.iter().zip(replies) {
            let contact = match batch_reply(reply) {
                BatchRead::Gone => None,
                BatchRead::Read(contact) => Some(*contact),
                BatchRead::Alone => alone(self.contact(id))?,
            };
            if let Some(contact) = contact {
                cards.push(graph_card(contact));
            }
        }

        Ok(cards)
    }

    /// Updates the contact `id` read at the changeKey `if_match`.
    ///
    /// Graph contacts take no If-Match (docs/providers.md), so the contact
    /// is read first: one the server holds at another changeKey, or a
    /// changeKey unknown, is a conflict (412) and is not written over, left
    /// for the next listing to merge.
    ///
    /// The PATCH is trimmed to the fields changed since the base; without
    /// one, the create-shaped body cannot clear fields but carries none of
    /// the nulls Outlook rejects with HTTP 500.
    pub fn update_card(
        &mut self,
        id: &str,
        vcard: &str,
        base_vcard: Option<&str>,
        if_match: Option<&str>,
    ) -> Result<Card, BridgeError> {
        let held = self.read_card(id)?;
        if moved(held.etag.as_deref(), if_match) {
            return Err(changed_since_read(id));
        }

        let contact = match base_vcard {
            Some(base) => MsgraphContact::update_from_vcard(vcard, base)?,
            None => MsgraphContact::create_from_vcard(vcard)?,
        };
        let auth = self.auth();

        let coroutine = msgraph_contact_update(IO, &auth, "me", id, &contact);
        let mut updated = self.run(coroutine)?;

        // NOTE: update responses cannot $expand, so the full stash
        // (a delta may skip it in the body) is re-attached first.
        updated.single_value_extended_properties =
            MsgraphContact::from_vcard(vcard)?.single_value_extended_properties;
        Ok(graph_card(updated))
    }

    /// The updates of `chunk` kept from being written, by index, with why:
    /// one naming no changeKey, or whose contact the server holds at another
    /// changeKey than it was read at, as [`Self::update_card`] guards. The
    /// contacts are read 20 to a `$batch`; one gone is left to its PATCH.
    fn stale_updates(
        &mut self,
        chunk: &[PushChange],
    ) -> Result<BTreeMap<usize, String>, BridgeError> {
        let updates = update_ids(chunk)?;
        if updates.is_empty() {
            return Ok(BTreeMap::new());
        }

        let ids: Vec<&str> = updates.iter().map(|(_, id)| *id).collect();
        let held: BTreeMap<String, Option<String>> = self
            .read_cards(&ids)?
            .into_iter()
            .map(|card| (card.id, card.etag))
            .collect();
        Ok(stale(chunk, &updates, &held))
    }

    /// Deletes the Graph contact `id`.
    pub fn delete_card(&mut self, id: &str) -> Result<(), BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_contact_delete(IO, &auth, "me", id);
        self.run(coroutine)?;

        Ok(())
    }

    /// Pushes one round of changes as $batch calls, chunks of
    /// [`GRAPH_BATCH_CHUNK`].
    ///
    /// Each inner status is one change's outcome: a rejected change does
    /// not fail its round, and a 404 on a destroy has converged.
    ///
    /// An update is guarded by the changeKey it was read at, the contacts
    /// read first ([`Self::stale_updates`]): one changed on the server since
    /// is not written over but answered rejected, left pending for the next
    /// listing to merge (pimdir SYNC §5).
    pub fn push_cards(
        &mut self,
        folder: &str,
        changes: &[PushChange],
    ) -> Result<Vec<PushOutcome>, BridgeError> {
        let auth = self.auth();
        let create_url = if folder.is_empty() {
            "/me/contacts".to_string()
        } else {
            format!("/me/contactFolders/{folder}/contacts")
        };

        let mut outcomes = Vec::with_capacity(changes.len());
        for chunk in changes.chunks(GRAPH_BATCH_CHUNK) {
            let stale = self.stale_updates(chunk)?;
            let mut requests = Vec::with_capacity(chunk.len());
            for (index, change) in chunk.iter().enumerate() {
                if let Some(error) = stale.get(&index) {
                    outcomes.push(rejected(change.reference.clone(), error.clone(), false));
                    continue;
                }
                let request = match change.op.as_str() {
                    "create" => {
                        let vcard = required(&change.vcard, "create", "vcard")?;
                        GraphBatchRequest {
                            id: index.to_string(),
                            method: "POST",
                            url: create_url.clone(),
                            headers: Some(GraphBatchHeaders::JSON),
                            body: Some(MsgraphContact::create_from_vcard(vcard)?),
                        }
                    }
                    "update" => {
                        let id = required(&change.id, "update", "id")?;
                        let vcard = required(&change.vcard, "update", "vcard")?;
                        let contact = match change.base_vcard.as_deref() {
                            Some(base) => MsgraphContact::update_from_vcard(vcard, base)?,
                            None => MsgraphContact::create_from_vcard(vcard)?,
                        };
                        GraphBatchRequest {
                            id: index.to_string(),
                            method: "PATCH",
                            url: format!("/me/contacts/{id}"),
                            headers: Some(GraphBatchHeaders::JSON),
                            body: Some(contact),
                        }
                    }
                    "destroy" => {
                        let id = required(&change.id, "destroy", "id")?;
                        GraphBatchRequest {
                            id: index.to_string(),
                            method: "DELETE",
                            url: format!("/me/contacts/{id}"),
                            headers: None,
                            body: None,
                        }
                    }
                    op => return Err(format!("Unknown Graph push op `{op}`").into()),
                };
                requests.push(request);
            }
            if requests.is_empty() {
                continue;
            }

            let url = parse_graph_url(&format!("{MSGRAPH_API_BASE}$batch"))?;
            let batch = GraphBatch { requests };
            let request =
                MsgraphRequest::post_json(&auth, url, &batch).map_err(|err| chain(&err))?;
            let coroutine = msgraph_send::<_, GraphBatchReplies>(IO, request);
            let out = self.run(coroutine)?;

            let mut replies: BTreeMap<String, GraphBatchReply> = out
                .responses
                .into_iter()
                .map(|reply| (reply.id.clone(), reply))
                .collect();

            for (index, change) in chunk.iter().enumerate() {
                if stale.contains_key(&index) {
                    continue;
                }
                let Some(reply) = replies.remove(&index.to_string()) else {
                    return Err(format!("Graph batch response is missing request {index}").into());
                };

                outcomes.push(batch_outcome(change, reply));
            }
        }

        Ok(outcomes)
    }

    /// Lists the contact changes since `delta_link`, every contact
    /// without one.
    ///
    /// Rows carry only the id and changeKey, bodies being fetched apart.
    /// [`None`] when the server expired the link (HTTP 410).
    pub fn delta_cards(
        &mut self,
        folder: &str,
        delta_link: Option<&str>,
    ) -> Result<Option<CardDelta>, BridgeError> {
        let auth = self.auth();
        let folder = (!folder.is_empty()).then_some(folder);

        let first = match delta_link {
            Some(link) => {
                let url = parse_graph_url(link)?;
                self.run_delta(msgraph_send(IO, MsgraphRequest::get(&auth, url)))?
            }
            None => {
                let select = Some("changeKey");
                let coroutine = msgraph_contact_delta(IO, &auth, "me", folder, select, None);
                self.run_delta(coroutine)?
            }
        };
        let Some(mut page) = first else {
            return Ok(None);
        };

        let mut delta = CardDelta {
            changed: Vec::new(),
            vanished: Vec::new(),
            token: None,
            complete: false,
        };

        loop {
            for row in page.value {
                if row.removed.is_some() {
                    delta.vanished.push(row.contact.id);
                } else {
                    delta.changed.push(Card {
                        uri: row.contact.id.clone(),
                        id: row.contact.id,
                        etag: row.contact.change_key,
                        vcard: String::new(),
                        vcard_base64: None,
                        books: Vec::new(),
                    });
                }
            }

            if page.delta_link.is_some() {
                delta.token = page.delta_link;
            }
            match page.next_link {
                Some(next) => {
                    let url = parse_graph_url(&next)?;
                    page =
                        match self.run_delta(msgraph_send(IO, MsgraphRequest::get(&auth, url)))? {
                            Some(page) => page,
                            None => return Ok(None),
                        };
                }
                None => break,
            }
        }

        Ok(Some(delta))
    }

    /// Runs one delta request, an expired link (HTTP 410) as [`None`]:
    /// [`Self::run`] erases the status the fallback needs.
    fn run_delta(
        &mut self,
        coroutine: impl Future<
            Output = Result<MsgraphSendOutput<MsgraphContactDeltaResponse>, MsgraphSendError>,
        >,
    ) -> Result<Option<MsgraphContactDeltaResponse>, BridgeError> {
        match self.try_run(coroutine)? {
            Ok(page) => Ok(Some(page)),
            Err(err) if err.status() == Some(410) => Ok(None),
            Err(err) => Err(coroutine_error(&err)),
        }
    }
}

/// The books of every contact folder at every depth, each level after
/// the one above it, behind the default Contacts folder
/// ([`graph_default_book`]); `list` answers every folder of a parent, the
/// top level for none.
///
/// A book is keyed by its folder's id, never by its name. URLs are left
/// empty for the caller, which alone knows the account.
fn folder_books(
    mut list: impl FnMut(Option<&str>) -> Result<Vec<MsgraphContactFolder>, BridgeError>,
) -> Result<Vec<Addressbook>, BridgeError> {
    let mut books = vec![graph_default_book()];
    let mut parents: VecDeque<Option<String>> = VecDeque::from([None]);

    while let Some(parent) = parents.pop_front() {
        for folder in list(parent.as_deref())? {
            if folder.id.is_empty() {
                continue;
            }
            parents.push_back(Some(folder.id.clone()));
            books.push(Addressbook {
                name: if folder.display_name.is_empty() {
                    folder.id.clone()
                } else {
                    folder.display_name
                },
                id: folder.id,
                url: String::new(),
                description: None,
                color: None,
                role: String::new(),
                writable: true,
            });
        }
    }

    Ok(books)
}

/// What a `$batch` answered for one contact.
#[derive(Debug)]
enum BatchRead {
    /// Graph no longer holds it (404): left out.
    Gone,
    /// The contact, read.
    Read(Box<MsgraphContact>),
    /// Not served (throttled, failing, missing or unreadable): read again
    /// alone.
    Alone,
}

/// What a `$batch` answered for one contact: read, gone, or to read again
/// alone.
fn batch_reply(reply: Option<MsgraphBatchResponse>) -> BatchRead {
    match reply {
        Some(reply) if reply.status == 404 => BatchRead::Gone,
        Some(reply) if (200..300).contains(&reply.status) => {
            match reply.parse::<MsgraphContact>() {
                Ok(contact) => BatchRead::Read(Box::new(contact)),
                Err(_) => BatchRead::Alone,
            }
        }
        _ => BatchRead::Alone,
    }
}

/// Whether a lone update read at the changeKey `if_match` meets a contact
/// held at `held`: none named, or another one, is a conflict never sent.
fn moved(held: Option<&str>, if_match: Option<&str>) -> bool {
    if_match.is_none() || held != if_match
}

/// The updates of `chunk`, by index, with the id each addresses.
fn update_ids(chunk: &[PushChange]) -> Result<Vec<(usize, &str)>, BridgeError> {
    let mut updates = Vec::new();
    for (index, change) in chunk.iter().enumerate() {
        if change.op == "update" {
            updates.push((index, required(&change.id, "update", "id")?));
        }
    }
    Ok(updates)
}

/// The `updates` of `chunk` kept from being written, by index, with why:
/// one naming no changeKey, or whose contact the server `held` at another
/// changeKey than it was read at. One gone is left to its PATCH.
fn stale(
    chunk: &[PushChange],
    updates: &[(usize, &str)],
    held: &BTreeMap<String, Option<String>>,
) -> BTreeMap<usize, String> {
    let mut stale = BTreeMap::new();
    for (index, id) in updates {
        let read = chunk[*index].if_match.as_deref();
        if let Some(key) = held.get(*id)
            && (read.is_none() || key.as_deref() != read)
        {
            stale.insert(*index, changed_since_read(id).message);
        }
    }
    stale
}

/// The outcome of `change` its inner `$batch` reply tells: accepted on a
/// 2xx, or a destroy of a contact already gone (404), with the id and
/// changeKey Graph gave; else rejected, refused as it stands when
/// [`graph_refuses`] says so.
fn batch_outcome(change: &PushChange, reply: GraphBatchReply) -> PushOutcome {
    let accepted =
        (200..300).contains(&reply.status) || (change.op == "destroy" && reply.status == 404);
    if accepted {
        let body = reply.body.unwrap_or_default();
        return PushOutcome {
            reference: change.reference.clone(),
            accepted: true,
            id: body.get("id").and_then(|id| id.as_str()).map(Into::into),
            etag: body
                .get("changeKey")
                .and_then(|key| key.as_str())
                .map(Into::into),
            ..Default::default()
        };
    }

    let error = reply.body.as_ref().and_then(|body| body.get("error"));
    let field = |name: &str| {
        error
            .and_then(|error| error.get(name))
            .and_then(|value| value.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let (code, message) = (field("code"), field("message"));
    rejected(
        change.reference.clone(),
        format!("HTTP {} {message}", reply.status),
        graph_refuses(reply.status, &code, &message),
    )
}

/// The conflict of an update of `id` whose contact the server changed since
/// it was read: a precondition failed (412), as a stale If-Match is.
fn changed_since_read(id: &str) -> BridgeError {
    BridgeError {
        message: format!("Graph contact {id} changed on the server since it was read"),
        status: Some(412),
        ..Default::default()
    }
}

/// An io-msgraph contact as a [`Card`]: the Graph id as id and uri, the
/// changeKey as ETag.
fn graph_card(contact: MsgraphContact) -> Card {
    let vcard = contact.to_vcard();
    Card {
        id: contact.id.clone(),
        uri: contact.id,
        etag: contact.change_key,
        vcard,
        vcard_base64: None,
        books: Vec::new(),
    }
}

/// The default Contacts folder, the account's default book.
///
/// Graph serves it outside the folder list, an empty folder id addressing
/// it, and a contact lands there when no folder is named.
fn graph_default_book() -> Addressbook {
    Addressbook {
        id: String::new(),
        name: "Contacts".to_string(),
        url: String::new(),
        description: None,
        color: None,
        role: default_role(true),
        writable: true,
    }
}

/// The request a batched card read sends beside the shared `$batch`
/// ([`Msgraph::batch`]): one contact on its own.
impl<H: Host> Msgraph<'_, H> {
    /// Reads one contact, its stash expanded.
    fn contact(&mut self, id: &str) -> Result<MsgraphContact, BridgeError> {
        let auth = self.auth();
        let expand = Some(MSGRAPH_CONTACT_STASH_EXPAND);
        let coroutine = msgraph_contact_get(IO, &auth, "me", id, expand);
        self.run(coroutine)
    }
}

/// The address one contact is read at: the read [`msgraph_contact_get`]
/// sends, its stash expanded.
fn contact_url(id: &str) -> Result<Url, BridgeError> {
    let mut url = graph_url(&format!("me/contacts/{id}"))?;
    url.query_pairs_mut()
        .append_pair("$expand", MSGRAPH_CONTACT_STASH_EXPAND);
    Ok(url)
}

/// The Graph JSON batching envelope (`POST $batch`).
#[derive(Serialize)]
struct GraphBatch {
    requests: Vec<GraphBatchRequest>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GraphBatchRequest {
    id: String,
    method: &'static str,
    url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    headers: Option<GraphBatchHeaders>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<MsgraphContact>,
}

#[derive(Serialize)]
struct GraphBatchHeaders {
    #[serde(rename = "Content-Type")]
    content_type: &'static str,
}

impl GraphBatchHeaders {
    const JSON: Self = Self {
        content_type: "application/json",
    };
}

#[derive(Deserialize)]
struct GraphBatchReplies {
    #[serde(default)]
    responses: Vec<GraphBatchReply>,
}

#[derive(Deserialize)]
struct GraphBatchReply {
    id: String,
    status: u16,
    #[serde(default)]
    body: Option<Value>,
}

#[cfg(test)]
mod tests {
    //! The Graph card decisions over parsed replies: a `$batch` reply read,
    //! gone or sent again alone, the folder walk, the push's outcomes and
    //! its changeKey guard; the single read's request resumed by hand.

    use core::future::Future;
    use std::{
        collections::{BTreeMap, BTreeSet},
        pin::pin,
    };

    use io_free::{
        buffer::ReadBufferNone,
        pump::{Pump, PumpState},
    };
    use io_http::coroutine::{Http, HttpYield};
    use io_msgraph::v1::rest::{
        batch::MsgraphBatchResponse,
        users::{
            contact_folders::MsgraphContactFolder,
            contacts::{
                MsgraphContact, get::msgraph_contact_get, vcard::MSGRAPH_CONTACT_STASH_EXPAND,
            },
        },
    };
    use serde_json::{Value, from_value, json};

    use crate::{
        client::{
            Auth,
            msgraph::{IO, batched, relative},
        },
        contact::{
            msgraph::{
                BatchRead, GraphBatchReply, batch_outcome, batch_reply, contact_url, folder_books,
                graph_card, graph_default_book, moved, stale, update_ids,
            },
            push::PushChange,
        },
    };

    fn contact(id: &str) -> Value {
        json!({
            "id": id,
            "changeKey": format!("ck-{id}"),
            "displayName": format!("Jane {id}"),
            "givenName": "Jane",
            "surname": id,
            "emailAddresses": [{"name": format!("Jane {id}"), "address": format!("{id}@example.com")}],
            "singleValueExtendedProperties": [{
                "id": "String {c8e5e5cf-3f6c-4f0a-9d4e-52f1e7b2a9d3} Name cardamum-vcard",
                "value": format!("NOTE:kept {id}"),
            }],
        })
    }

    fn reply(status: u16, body: Value) -> Option<MsgraphBatchResponse> {
        Some(MsgraphBatchResponse {
            id: "0".into(),
            status,
            body: Some(body),
            ..Default::default()
        })
    }

    /// A contact read inside a `$batch` builds the card the one-by-one read
    /// builds, its stash riding along.
    #[test]
    fn a_batched_read_builds_the_cards_the_one_by_one_read_built() {
        let BatchRead::Read(read) = batch_reply(reply(200, contact("AAMkc000="))) else {
            panic!("a served contact not read");
        };
        let single: MsgraphContact = from_value(contact("AAMkc000=")).unwrap();

        let (batched, single) = (graph_card(*read), graph_card(single));
        assert_eq!(
            (&batched.id, &batched.uri, &batched.etag, &batched.vcard),
            (&single.id, &single.uri, &single.etag, &single.vcard)
        );
        assert!(batched.vcard.contains("NOTE:kept"), "the stash rode along");
    }

    /// A reply the batch could not serve, throttled, failing or missing, is
    /// read again alone; so is one Graph served unreadable.
    #[test]
    fn a_batch_graph_could_not_serve_is_read_again_alone() {
        let throttled = json!({"error": {"code": "TooManyRequests"}});
        assert!(matches!(
            batch_reply(reply(429, throttled)),
            BatchRead::Alone
        ));
        assert!(matches!(batch_reply(None), BatchRead::Alone));
        assert!(matches!(
            batch_reply(reply(200, json!("not a contact"))),
            BatchRead::Alone
        ));
    }

    /// Only the requests the batch refused go alone: 429, 503 and 500; a
    /// served one is read from the batch.
    #[test]
    fn only_the_requests_the_batch_refused_are_read_again() {
        for status in [429, 503, 500] {
            let refused = json!({"error": {"code": "Refused"}});
            assert!(
                matches!(batch_reply(reply(status, refused)), BatchRead::Alone),
                "{status}"
            );
        }
        assert!(matches!(
            batch_reply(reply(200, contact("AAMkc001="))),
            BatchRead::Read(_)
        ));
    }

    /// A contact gone since the delta (404 inside the batch) is left out,
    /// never read again alone.
    #[test]
    fn a_contact_gone_since_the_delta_is_left_out() {
        let gone = json!({"error": {"code": "ErrorItemNotFound"}});
        assert!(matches!(batch_reply(reply(404, gone)), BatchRead::Gone));
    }

    /// The URL the first request of `coroutine` asks for, resumed by hand
    /// once.
    fn requested<T>(coroutine: impl Future<Output = T>) -> String {
        let coroutine = pin!(coroutine);
        let mut pump = Pump::<Http, _, _>::new(coroutine, ReadBufferNone::default());
        match pump.resume() {
            PumpState::Yielded {
                request: HttpYield::Send(params),
                ..
            } => params.request.url.to_string(),
            _ => panic!("no request sent"),
        }
    }

    /// A contact read inside a `$batch` asks what io-msgraph's single read
    /// asks, its stash expanded.
    #[test]
    fn a_batched_read_asks_what_the_single_read_asks() {
        let auth = Auth::bearer("token");
        let ids = ["AAMk-1=", "AAMkAGI2_x-y=="];

        let mut asked = BTreeSet::new();
        let urls: Vec<_> = ids.iter().map(|id| contact_url(id).unwrap()).collect();
        batched(
            |requests| {
                asked.extend(requests.iter().map(|request| request.url.clone()));
                Ok(Vec::new())
            },
            &urls,
        )
        .unwrap();

        for id in ids {
            let expand = Some(MSGRAPH_CONTACT_STASH_EXPAND);
            let single = requested(msgraph_contact_get(IO, &auth, "me", id, expand));
            assert_eq!(single, contact_url(id).unwrap().to_string());
            assert!(asked.contains(&relative(&contact_url(id).unwrap())));
        }
    }

    /// A folder below the top level is a book of its own, at any depth,
    /// each level after the one above it, behind the default book.
    #[test]
    fn a_contact_folder_below_the_top_level_is_listed() {
        let folder = |id: &str, name: &str| -> MsgraphContactFolder {
            from_value(json!({"id": id, "displayName": name})).unwrap()
        };
        let mut parents = Vec::new();

        let books = folder_books(|parent| {
            parents.push(parent.map(str::to_string));
            Ok(match parent {
                None => vec![folder("F", "Family")],
                Some("F") => vec![folder("K", "Kids"), folder("C", "Cousins")],
                Some("K") => vec![folder("S", "School"), folder("", "Nameless")],
                Some("C" | "S") => Vec::new(),
                other => panic!("unexpected parent {other:?}"),
            })
        })
        .unwrap();

        let listed: Vec<(&str, &str)> = books
            .iter()
            .map(|book| (book.id.as_str(), book.name.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                ("", "Contacts"),
                ("F", "Family"),
                ("K", "Kids"),
                ("C", "Cousins"),
                ("S", "School"),
            ]
        );
        let parents: Vec<Option<&str>> = parents.iter().map(Option::as_deref).collect();
        assert_eq!(parents, [None, Some("F"), Some("K"), Some("C"), Some("S")]);
    }

    fn change(value: Value) -> PushChange {
        from_value(value).unwrap()
    }

    fn batch(status: u16, body: Value) -> GraphBatchReply {
        GraphBatchReply {
            id: "0".into(),
            status,
            body: Some(body),
        }
    }

    /// A change Graph refuses as it stands inside a `$batch` is answered
    /// refused, one throttled or failing on Graph's side is not; a create
    /// taken is accepted under the id and changeKey Graph gave.
    #[test]
    fn a_batched_change_refused_as_it_stands_is_told_refused() {
        let vcard = "BEGIN:VCARD\r\nVERSION:4.0\r\nFN:Jane\r\nEND:VCARD\r\n";
        let create = change(json!({"ref": "a", "op": "create", "vcard": vcard}));
        let error =
            |code: &str, message: &str| json!({"error": {"code": code, "message": message}});

        let taken = batch_outcome(&create, batch(201, json!({"id": "n0", "changeKey": "k0"})));
        assert!(taken.accepted);
        assert_eq!(taken.id.as_deref(), Some("n0"));
        assert_eq!(taken.etag.as_deref(), Some("k0"));

        let told = |status, body| {
            let outcome = batch_outcome(&create, batch(status, body));
            (outcome.accepted, outcome.refused)
        };
        assert_eq!(
            told(400, error("ErrorInvalidProperty", "bad")),
            (false, true)
        );
        assert_eq!(told(429, error("TooManyRequests", "slow")), (false, false));
        assert_eq!(
            told(503, error("ServiceUnavailable", "down")),
            (false, false)
        );

        let destroy = change(json!({"ref": "d", "op": "destroy", "id": "k9"}));
        let gone = batch_outcome(&destroy, batch(404, error("ErrorItemNotFound", "gone")));
        assert!(
            gone.accepted,
            "a destroy of a contact already gone converged"
        );
    }

    /// A vCard of the contact named `name`.
    fn vcard(name: &str) -> String {
        format!("BEGIN:VCARD\r\nVERSION:4.0\r\nFN:{name}\r\nN:{name};;;;\r\nEND:VCARD\r\n")
    }

    fn update(reference: &str, id: &str, key: Option<&str>) -> PushChange {
        change(json!({
            "ref": reference,
            "op": "update",
            "id": id,
            "vcard": vcard("Jane Phone"),
            "baseVcard": vcard("Jane"),
            "ifMatch": key,
        }))
    }

    /// A contact the server edited between the listing and the push is not
    /// written over; the other contact of the round is, and so is one gone
    /// since, left to its PATCH. An update naming no changeKey is kept back
    /// too.
    #[test]
    fn a_contact_edited_on_the_server_since_the_listing_is_not_written_over() {
        let vcard = vcard("Jane");
        let chunk = vec![
            update("jane", "k1", Some("ck-k1-0")),
            update("joe", "k2", Some("ck-k2-0")),
            change(json!({"ref": "new", "op": "create", "vcard": vcard})),
            update("gone", "k3", Some("ck-k3-0")),
            update("blind", "k4", None),
        ];
        let updates = update_ids(&chunk).unwrap();
        assert_eq!(updates, [(0, "k1"), (1, "k2"), (3, "k3"), (4, "k4")]);

        let held = BTreeMap::from([
            ("k1".to_string(), Some("ck-k1-1".to_string())),
            ("k2".to_string(), Some("ck-k2-0".to_string())),
            ("k4".to_string(), Some("ck-k4-0".to_string())),
        ]);
        let stale = stale(&chunk, &updates, &held);

        assert_eq!(stale.keys().copied().collect::<Vec<_>>(), [0, 4]);
        assert!(stale[&0].contains("k1"));
    }

    /// A lone update over a changeKey the server moved past, or naming
    /// none, is a conflict never sent.
    #[test]
    fn a_lone_update_over_a_moved_change_key_is_never_sent() {
        assert!(moved(Some("ck-k1-1"), Some("ck-k1-0")));
        assert!(moved(Some("ck-k1-0"), None));
        assert!(!moved(Some("ck-k1-0"), Some("ck-k1-0")));
    }

    /// The folder Graph serves outside the folder list is where a contact
    /// lands when none is named: the default book.
    #[test]
    fn the_default_contacts_folder_is_the_default_book() {
        let book = graph_default_book();

        assert_eq!(book.id, "");
        assert_eq!(book.role, "default");
        assert!(book.writable);
    }
}
