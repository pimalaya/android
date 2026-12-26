//! # Contacts
//!
//! The contact domain: addressbooks and vCards as they cross the bridge,
//! and the [`Contacts`] router dispatching each operation on its backend.
//!
//! [`carddav`], [`msgraph`], [`jmap`] and [`gpeople`] add the contact verbs
//! to their backend. The rest works on vCard text alone: the field model
//! ([`fields`], [`form`]), merges and duplicates ([`merge`],
//! [`dedup`], [`group`]), and the sync policy ([`push`], [`sync`]).

pub mod carddav;
pub mod dedup;
pub mod fields;
pub mod form;
pub mod gpeople;
pub mod group;
pub mod jmap;
pub mod merge;
mod msgraph;
pub mod push;
pub mod sync;

use io_webdav::rfc6578::sync_collection::WebdavSyncDelta;
use serde::Serialize;

use crate::{
    account::{self, Account, Backend},
    client::{
        Client, Host,
        jmap::Jmap,
        msgraph::Msgraph,
        parse_url,
        webdav::{Webdav, href_resource},
    },
    contact::{
        gpeople::Gpeople,
        push::{PushChange, PushOutcome},
    },
    error::BridgeError,
};

/// One addressbook surfaced to the Java client.
#[derive(Serialize)]
pub struct Addressbook {
    /// Last non-empty path segment of the collection URL.
    pub id: String,
    /// Human-readable name (display name, falling back to the id).
    pub name: String,
    /// Absolute collection URL, the target of every card operation.
    pub url: String,
    /// Free-form description, when the server exposes one.
    pub description: Option<String>,
    /// Display colour (`#RRGGBB`), when the server exposes one.
    pub color: Option<String>,
    /// What the source says the book is for, in pimdir's role vocabulary.
    ///
    /// [`crate::offline::DEFAULT_ROLE`] for the one it writes to when none
    /// is named, empty where it says nothing.
    pub role: String,
    /// Whether the user may write into it, true where the source says
    /// nothing.
    pub writable: bool,
}

/// One vCard surfaced to the Java client.
#[derive(Serialize)]
pub struct Card {
    /// Display identifier (resource name with any `.vcf` stripped).
    pub id: String,
    /// Resource name exactly as the server returned it, the addressing
    /// key of updates and deletes (servers need not suffix `.vcf`).
    pub uri: String,
    /// Entity tag guarding concurrent updates, when the server sent one.
    pub etag: Option<String>,
    /// The vCard as text, read lossily where its bytes are not UTF-8.
    pub vcard: String,
    /// The bytes the server sent, as base64, where they are not UTF-8: what
    /// the store keeps and hashes (pimdir STORAGE §5), `vcard` being only
    /// what the phone is shown.
    #[serde(rename = "vcardBase64", skip_serializing_if = "Option::is_none")]
    pub vcard_base64: Option<String>,
    /// Ids of the addressbooks the card is a member of.
    ///
    /// Set where cards are account-level with m:n memberships (JMAP book
    /// ids, Google group ids), empty where a card lives in the one
    /// collection it was listed from (CardDAV, Graph).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub books: Vec<String>,
}

/// Incremental changes of one collection since a sync cursor.
#[derive(Serialize)]
pub struct CardDelta {
    /// Cards created or updated since the cursor, spine-only or full per
    /// backend.
    pub changed: Vec<Card>,
    /// Resource names removed since the cursor.
    pub vanished: Vec<String>,
    /// The next cursor, when the backend issued one.
    pub token: Option<String>,
    /// True when the round listed the complete member set (an initial
    /// round, or an expired cursor re-run as one).
    pub complete: bool,
}

/// One account's addressbooks and cards, as the bridge routes them.
pub struct Contacts<'c, H> {
    /// The client the requests go through.
    pub client: &'c mut Client<H>,
    /// The account whose backend serves every operation.
    pub account: &'c Account<'c>,
}

/// The card [`Contacts::create_card`] files.
pub struct CardCreate<'a> {
    /// On CardDAV the whole resource name asked for, which a server may
    /// replace with its own; the other backends name the card themselves.
    pub id: &'a str,
    /// The vCard text.
    pub vcard: &'a str,
}

/// The card [`Contacts::update_card`] writes.
pub struct CardUpdate<'a> {
    /// The card's display identifier, the addressing key of a row with no
    /// resource name.
    pub id: &'a str,
    /// The resource name as the server returned it, empty when unknown.
    pub uri: &'a str,
    /// The edited vCard text.
    pub vcard: &'a str,
    /// The state last synced with the server, [`None`] when unknown.
    pub base_vcard: Option<&'a str>,
    /// The ETag guarding the write, [`None`] when unknown.
    pub etag: Option<&'a str>,
}

/// The card [`Contacts::delete_card`] removes.
pub struct CardDelete<'a> {
    /// The card's display identifier, as [`CardUpdate::id`].
    pub id: &'a str,
    /// The resource name, as [`CardUpdate::uri`].
    pub uri: &'a str,
    /// The ETag guarding the deletion, [`None`] when unknown.
    pub etag: Option<&'a str>,
}

/// The memberships [`Contacts::update_card_books`] changes.
pub struct CardBooksUpdate<'a> {
    /// The card's id.
    pub id: &'a str,
    /// The ids of the addressbooks the card joins.
    pub add: &'a [String],
    /// The ids of the addressbooks the card leaves.
    pub remove: &'a [String],
}

/// The protocol-agnostic card and addressbook API, each method routing
/// to the backend behind the account's base URL.
impl<H: Host> Contacts<'_, H> {
    /// Lists the account's addressbooks, with the absolute collection URL
    /// every card operation targets.
    ///
    /// Doubles as the connection check during onboarding.
    pub fn list_addressbooks(&mut self) -> Result<Vec<Addressbook>, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Carddav => Webdav {
                client: self.client,
                auth: account.auth,
            }
            .list_addressbooks(&parse_url(account.base_url)?),
            Backend::Graph => {
                let mut books = Msgraph {
                    client: self.client,
                    token: account.auth.secret(),
                }
                .list_addressbooks()?;
                for book in &mut books {
                    let segment = match book.id.is_empty() {
                        true => account::MSGRAPH_DEFAULT_FOLDER,
                        false => &book.id,
                    };
                    book.url = format!("{}/{segment}", account.base_url);
                }
                Ok(books)
            }
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                let mut books = Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .list_addressbooks()?;
                for book in &mut books {
                    // NOTE: the listing already put the account-scoped
                    // path there; only the base is missing.
                    book.url = format!("{}/{}", account.base_url, book.url);
                }
                Ok(books)
            }
            Backend::Google => {
                let mut books = Gpeople {
                    client: self.client,
                    token: account.auth.secret(),
                }
                .list_addressbooks()?;
                for book in &mut books {
                    let segment = match book.id.is_empty() {
                        true => account::GOOGLE_DEFAULT_BOOK,
                        false => &book.id,
                    };
                    book.url = format!("{}/{segment}", account.base_url);
                }
                Ok(books)
            }
        }
    }

    /// Lists the cards of the addressbook collection at
    /// `addressbook_url` (CardDAV, Graph); the account-level backends
    /// (JMAP, Google) read through their sync round instead.
    pub fn list_cards(&mut self, addressbook_url: &str) -> Result<Vec<Card>, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Carddav => Webdav {
                client: self.client,
                auth: account.auth,
            }
            .list_cards(&parse_url(addressbook_url)?),
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .list_cards(account::graph_folder(account.base_url, addressbook_url)),
            backend => Err(format!(
                "Cards of a {} account are listed account-wide",
                backend.name(),
            )
            .into()),
        }
    }

    /// Lists the collection's changes since the cursor (RFC 6578 on DAV).
    ///
    /// No cursor runs the initial round: the complete member set and the
    /// next cursor. A rejected cursor, or a DAV server without
    /// sync-collection, re-runs one; the delta says whether it is complete,
    /// never a DAV listing the server cut short ([`Webdav::sync_collection`]).
    pub fn sync_cards(
        &mut self,
        addressbook_url: &str,
        cursor: Option<&str>,
    ) -> Result<CardDelta, BridgeError> {
        // NOTE: a JMAP initial round is paged, and only it knows whether
        // its listing reached the end; its deltas are never complete.
        let paged = self.account.backend == Backend::Jmap;
        let dav = self.account.backend == Backend::Carddav;
        let delta = self.sync_cards_round(addressbook_url, cursor)?;

        if let Some(mut delta) = delta {
            if !paged {
                delta.complete = round_complete(dav, cursor, delta.complete);
            }
            return Ok(delta);
        }

        // NOTE: the cursor was rejected, so re-run an initial round; a
        // still-rejected round must error, never read as an empty
        // collection (that would look remote-deleted).
        match self.sync_cards_round(addressbook_url, None)? {
            Some(mut delta) => {
                if !paged {
                    delta.complete = round_complete(dav, None, delta.complete);
                }
                Ok(delta)
            }
            None => Err(format!("Initial sync round rejected for {addressbook_url}").into()),
        }
    }

    /// One sync round against the backend behind the base URL;
    /// [`None`] when the server rejected the cursor.
    fn sync_cards_round(
        &mut self,
        addressbook_url: &str,
        cursor: Option<&str>,
    ) -> Result<Option<CardDelta>, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Carddav => {
                let url = parse_url(addressbook_url)?;
                let delta = Webdav {
                    client: self.client,
                    auth: account.auth,
                }
                .sync_cards(&url, cursor)?;
                Ok(delta.map(into_card_delta))
            }
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .delta_cards(
                account::graph_folder(account.base_url, addressbook_url),
                cursor,
            ),
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .changes_cards(cursor)
            }
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .sync_cards(cursor),
        }
    }

    /// Creates the card in the addressbook collection, returning it
    /// with its ETag, under the name the server filed it by.
    pub fn create_card(
        &mut self,
        addressbook_url: &str,
        card: &CardCreate,
    ) -> Result<Card, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Carddav => Webdav {
                client: self.client,
                auth: account.auth,
            }
            .create_card(&parse_url(addressbook_url)?, card.id, card.vcard),
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .create_card(
                account::graph_folder(account.base_url, addressbook_url),
                card.vcard,
            ),
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                let book_id = account::jmap_collection_id(addressbook_url);
                Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .create_card(book_id, card.vcard)
            }
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .create_card(card.vcard),
        }
    }

    /// Reads the card at the given resource name (as the server
    /// returned it) from the addressbook collection.
    pub fn read_card(&mut self, addressbook_url: &str, uri: &str) -> Result<Card, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Carddav => Webdav {
                client: self.client,
                auth: account.auth,
            }
            .read_card(&parse_url(addressbook_url)?, uri),
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .read_card(uri),
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .read_card(uri)
            }
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .read_card(uri),
        }
    }

    /// Updates the card in the addressbook collection, with its new ETag.
    ///
    /// The base vCard trims patches to the changed fields (CardDAV PUTs
    /// the full vCard). The ETag guards CardDAV and Google, and Graph by its
    /// changeKey read first. A JMAP update is only pushed in a round
    /// ([`Self::push_cards`]), guarded by the state its listing read.
    pub fn update_card(
        &mut self,
        addressbook_url: &str,
        card: &CardUpdate,
    ) -> Result<Card, BridgeError> {
        let account = self.account;
        let key = account::addressing_key(account.backend, card.id, card.uri);

        match account.backend {
            Backend::Carddav => {
                let url = parse_url(addressbook_url)?;
                let etag = Webdav {
                    client: self.client,
                    auth: account.auth,
                }
                .update_card(&url, &key, card.vcard, card.etag)?;

                Ok(Card {
                    id: card.id.to_string(),
                    uri: key,
                    etag,
                    vcard: card.vcard.to_string(),
                    vcard_base64: None,
                    books: Vec::new(),
                })
            }
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .update_card(&key, card.vcard, card.base_vcard, card.etag),
            Backend::Jmap => Err(format!(
                "JMAP contact {key} is updated in a round guarded by its listing's state"
            )
            .into()),
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .update_card(&key, card.vcard, card.base_vcard, card.etag),
        }
    }

    /// Deletes the card from the addressbook collection; the ETag
    /// guards the CardDAV deletion only.
    pub fn delete_card(
        &mut self,
        addressbook_url: &str,
        card: &CardDelete,
    ) -> Result<(), BridgeError> {
        let account = self.account;
        let key = account::addressing_key(account.backend, card.id, card.uri);

        match account.backend {
            Backend::Carddav => Webdav {
                client: self.client,
                auth: account.auth,
            }
            .delete_card(&parse_url(addressbook_url)?, &key, card.etag),
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .delete_card(&key),
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .delete_card(&key)
            }
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .delete_card(&key),
        }
    }

    /// Creates a batch of cards, returned in input order.
    ///
    /// Google-only: People is the one backend with a batch create verb,
    /// and its per-minute write quota throttles per-card calls.
    pub fn create_cards(&mut self, vcards: &[String]) -> Result<Vec<Card>, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .create_cards(vcards),
            _ => Err("Batch card creation is Google-only".into()),
        }
    }

    /// Deletes a batch of cards from the addressbook collection by id.
    /// Google-only, like [`Self::create_cards`].
    pub fn delete_cards(&mut self, ids: &[String]) -> Result<(), BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .delete_cards(ids),
            _ => Err("Batch card deletion is Google-only".into()),
        }
    }

    /// Pushes one round of changes as JMAP ContactCard/set or Graph $batch.
    ///
    /// Both answer one outcome per change, so a rejected card does not
    /// fail its round. Other backends push through their own verbs.
    pub fn push_cards(
        &mut self,
        addressbook_url: &str,
        changes: &[PushChange],
    ) -> Result<Vec<PushOutcome>, BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                let book_id = account::jmap_collection_id(addressbook_url);
                Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .push_cards(book_id, changes)
            }
            Backend::Graph => Msgraph {
                client: self.client,
                token: account.auth.secret(),
            }
            .push_cards(
                account::graph_folder(account.base_url, addressbook_url),
                changes,
            ),
            _ => Err("Batch card push is JMAP and Graph only".into()),
        }
    }

    /// Adds and removes the card's memberships by book id, on an
    /// account-level backend (JMAP addressBookIds, Google group members).
    pub fn update_card_books(&mut self, books: &CardBooksUpdate) -> Result<(), BridgeError> {
        let account = self.account;

        match account.backend {
            Backend::Jmap => {
                let session_url = account::jmap_session_url(account.base_url)?;
                Jmap {
                    client: self.client,
                    session_url,
                    auth: account.auth,
                }
                .update_card_books(books.id, books.add, books.remove)
            }
            Backend::Google => Gpeople {
                client: self.client,
                token: account.auth.secret(),
            }
            .update_card_books(books.id, books.add, books.remove),
            backend => Err(format!(
                "Memberships of a {} card are fixed to its collection",
                backend.name(),
            )
            .into()),
        }
    }
}

/// Whether a round asked from `cursor` is a complete listing, a DAV one
/// (`dav`) only when its delta says it is (`listed`): only a first round
/// lists the whole book, and a DAV server may cut it short or refuse a
/// member (RFC 6578 section 3.6), which no card is retired by.
fn round_complete(dav: bool, cursor: Option<&str>, listed: bool) -> bool {
    cursor.is_none() && (!dav || listed)
}

/// A sync-collection delta as a [`CardDelta`], hrefs as resource names,
/// complete as far as the listing goes unless the server cut it short or
/// refused a member row, whose change the token is past: none is given then.
///
/// The collection's own href, when a server lists it, yields an empty
/// name and is skipped.
fn into_card_delta(delta: WebdavSyncDelta) -> CardDelta {
    let changed = delta
        .changed
        .into_iter()
        .filter_map(|change| {
            let uri = href_resource(&change.href)?;
            Some(Card {
                id: uri.trim_end_matches(".vcf").to_string(),
                uri,
                etag: change.etag,
                vcard: String::new(),
                vcard_base64: None,
                books: Vec::new(),
            })
        })
        .collect();
    let vanished = delta
        .vanished
        .iter()
        .filter_map(|href| href_resource(href))
        .collect();

    CardDelta {
        changed,
        vanished,
        token: delta.sync_token.filter(|_| delta.unreadable.is_empty()),
        complete: !delta.truncated && delta.unreadable.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use io_webdav::{
        rfc4918::typed::WebdavUnreadableEntry,
        rfc6578::sync_collection::{WebdavSyncChange, WebdavSyncDelta},
    };

    use crate::contact::{into_card_delta, round_complete};

    /// A delta naming `c1.vcf` changed, cut short when `truncated`.
    fn delta(truncated: bool) -> WebdavSyncDelta {
        WebdavSyncDelta {
            changed: vec![WebdavSyncChange {
                href: "/book/c1.vcf".into(),
                etag: Some("e1".into()),
            }],
            sync_token: Some("t1".into()),
            truncated,
            ..Default::default()
        }
    }

    /// A first round the server cut short is no complete listing, so the
    /// engine retires no card it did not list (RFC 6578 section 3.6); a
    /// round asked from a cursor never is, and one off DAV always is.
    #[test]
    fn a_first_round_cut_short_is_not_complete() {
        let cut = into_card_delta(delta(true));

        assert!(
            !round_complete(true, None, cut.complete),
            "nothing is retired by absence"
        );
        assert_eq!(cut.changed.len(), 1);
        let whole = into_card_delta(delta(false));
        assert!(round_complete(true, None, whole.complete));
        assert!(!round_complete(true, Some("t0"), whole.complete));
        assert!(round_complete(false, None, false));
    }

    /// Members a server names by absolute hrefs, on another server or over
    /// plain `http`, become bare resource names, which `read_card` sends to
    /// the configured collection: the credential never leaves its origin.
    #[test]
    fn a_member_named_on_another_origin_is_read_on_the_configured_one() {
        let mut named = delta(false);
        named.changed = [
            "https://evil.example.org/book/c8.vcf",
            "http://dav.example.com/book/c9.vcf",
        ]
        .into_iter()
        .map(|href| WebdavSyncChange {
            href: href.into(),
            etag: None,
        })
        .collect();
        named.vanished = vec![
            "https://evil.example.org/book/c7.vcf".into(),
            "/book/".into(),
        ];

        let delta = into_card_delta(named);

        let uris: Vec<&str> = delta.changed.iter().map(|card| card.uri.as_str()).collect();
        assert_eq!(uris, ["c8.vcf", "c9.vcf"]);
        assert_eq!(delta.changed[0].id, "c8");
        assert_eq!(
            delta.vanished,
            ["c7.vcf"],
            "the collection itself is no member"
        );
    }

    /// A first round holding a card the server refused (a `403` row) is
    /// no complete listing, so the engine does not retire that card.
    #[test]
    fn a_first_round_with_a_refused_card_is_not_complete() {
        let mut refused = delta(false);
        refused.unreadable.push(WebdavUnreadableEntry {
            id: "c2.vcf".into(),
            href: "/book/c2.vcf".into(),
            status: Some(403),
            ..Default::default()
        });

        let delta = into_card_delta(refused);

        assert!(
            !round_complete(true, None, delta.complete),
            "the refused card is not retired"
        );
        assert_eq!(delta.changed.len(), 1);
    }

    /// The token of a delta holding a refused card is past its change: kept,
    /// no later delta lists it.
    #[test]
    fn a_delta_with_a_refused_card_moves_no_token() {
        let mut refused = delta(false);
        refused.unreadable.push(WebdavUnreadableEntry::default());

        let delta = into_card_delta(refused);

        assert_eq!(delta.token, None);
        assert_eq!(delta.changed.len(), 1);
    }
}
