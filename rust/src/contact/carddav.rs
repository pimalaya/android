//! # CardDAV
//!
//! The contact verbs of the [`Webdav`] backend: the RFC 6352 addressbook
//! and card verbs, and the RFC 6578 sync-collection round.

use std::{borrow::Cow, collections::BTreeSet};

use io_free::io::Io;
use io_pim_discovery::{
    coroutine::Discovery,
    rfc6764::{service::DiscoveryDavService, well_known::discovery_dav_well_known_probe},
};
use io_webdav::{
    rfc4918::collection_path,
    rfc6352::{
        addressbook::{CarddavAddressbook as DavAddressbook, list::carddav_addressbook_list},
        card::{
            CarddavCardEntry,
            create::{CarddavCardCreateOk, carddav_card_create},
            delete::carddav_card_delete,
            list::{CarddavCardListOptions, carddav_card_list},
            multiget::carddav_card_multiget,
            read::carddav_card_read,
            update::carddav_card_update,
        },
    },
    rfc6578::sync_collection::WebdavSyncDelta,
};
use log::warn;
use url::Url;
use vcard::tree::cst::VcardCst;

use crate::{
    client::{
        Host, USER_AGENT,
        webdav::{IO, Webdav, alone_read, alone_rows, keep_served, maybe_lossy, served},
    },
    contact::{Addressbook, Card},
    error::BridgeError,
};

/// CardDAV addressbook and card verbs.
impl<H: Host> Webdav<'_, H> {
    /// Lists the account's addressbooks, from the principal's home set.
    ///
    /// Doubles as the connection check during onboarding: any failure
    /// (TLS, auth, discovery walk) surfaces here.
    pub fn list_addressbooks(&mut self, base_url: &Url) -> Result<Vec<Addressbook>, BridgeError> {
        let auth = self.auth.authorization()?;

        // NOTE: RFC 6764 §5: a bare origin is not necessarily the
        // context root, so probe .well-known/carddav for the real one
        // (fastmail 404s outside /dav/*); no redirect keeps the origin.
        let base_url = match base_url.path() {
            "" | "/" => {
                let io = Io::<Discovery>::new();
                let probe =
                    discovery_dav_well_known_probe(io, base_url, DiscoveryDavService::Carddav);
                match self.client.run_discovery(probe) {
                    Ok(Some(root)) => root,
                    _ => base_url.clone(),
                }
            }
            _ => base_url.clone(),
        };
        let base_url = &base_url;

        // NOTE: some servers expose the home-set off the context root,
        // so a missing principal is not fatal.
        let principal = self
            .client
            .principal(base_url, &auth)?
            .unwrap_or_else(|| base_url.clone());

        let home_set = self
            .client
            .addressbook_home_set(&principal, &auth)?
            .ok_or_else(|| "No addressbook home set found".to_string())?;

        let coroutine =
            carddav_addressbook_list(IO, &home_set, Some(&auth), USER_AGENT, home_set.path());
        let addressbooks: BTreeSet<DavAddressbook> = self.client.run(&home_set, coroutine)?;

        Ok(addressbooks
            .into_iter()
            .map(|book| into_addressbook(&home_set, book))
            .collect())
    }

    /// Lists the cards of the addressbook collection at `url`.
    pub fn list_cards(&mut self, url: &Url) -> Result<Vec<Card>, BridgeError> {
        let auth = self.auth.authorization()?;
        let opts = CarddavCardListOptions::default();
        let coroutine = carddav_card_list(IO, url, Some(&auth), USER_AGENT, url.path(), &opts);
        let list = self.client.run(url, coroutine)?;

        // NOTE: a truncated listing would read as deletions downstream, and
        // so would a card listed without its data.
        if list.truncated {
            return Err(format!("CardDAV server truncated the card listing of {url}").into());
        }
        if let Some(card) = list.unreadable.first() {
            return Err(format!(
                "CardDAV listing of {url} is not whole, cards unreadable: {} ({} first)",
                list.unreadable.len(),
                card.id
            )
            .into());
        }

        Ok(list.cards.into_iter().map(into_card).collect())
    }

    /// Creates the card named `id` in the collection at `url`, returned
    /// under the name the server filed it by ([`into_created_card`]).
    pub fn create_card(&mut self, url: &Url, id: &str, vcard: &str) -> Result<Card, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = carddav_card_create(
            IO,
            url,
            Some(&auth),
            USER_AGENT,
            url.path(),
            id,
            normalize_vcard(vcard).as_bytes().to_vec(),
        );

        Ok(into_created_card(self.client.run(url, coroutine)?, vcard))
    }

    /// Reads the card at resource name `uri` in the collection at `url`.
    pub fn read_card(&mut self, url: &Url, uri: &str) -> Result<Card, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = carddav_card_read(IO, url, Some(&auth), USER_AGENT, url.path(), uri);
        let body = self.client.run(url, coroutine)?;
        let (vcard, vcard_base64) = served(body.data);

        Ok(Card {
            id: uri.trim_end_matches(".vcf").to_string(),
            uri: uri.to_string(),
            etag: body.etag,
            vcard,
            vcard_base64,
            books: Vec::new(),
        })
    }

    /// Updates the card at resource name `uri` in the collection at `url`,
    /// guarded by `if_match`, returning the new ETag if the server sent it.
    pub fn update_card(
        &mut self,
        url: &Url,
        uri: &str,
        vcard: &str,
        if_match: Option<&str>,
    ) -> Result<Option<String>, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = carddav_card_update(
            IO,
            url,
            Some(&auth),
            USER_AGENT,
            url.path(),
            uri,
            normalize_vcard(vcard).as_bytes().to_vec(),
            if_match,
        );

        Ok(self.client.run(url, coroutine)?.etag)
    }

    /// Deletes the card at resource name `uri` in the collection at `url`,
    /// guarded by `if_match`.
    pub fn delete_card(
        &mut self,
        url: &Url,
        uri: &str,
        if_match: Option<&str>,
    ) -> Result<(), BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine =
            carddav_card_delete(IO, url, Some(&auth), USER_AGENT, url.path(), uri, if_match);
        self.client.run(url, coroutine)?;

        Ok(())
    }

    /// Runs a sync-collection REPORT (RFC 6578) on the collection at `url`.
    ///
    /// A server without it is listed by PROPFIND, with no token: fine for
    /// an initial round, [`None`] for one with a cursor, as for a rejected
    /// token, so the caller re-runs it as an initial one.
    pub fn sync_cards(
        &mut self,
        url: &Url,
        sync_token: Option<&str>,
    ) -> Result<Option<WebdavSyncDelta>, BridgeError> {
        self.sync_collection(url, sync_token, Default::default())
    }

    /// Fetches the cards at the given resource names in the collection at
    /// `url`, by an addressbook-multiget REPORT.
    ///
    /// A row answered 404 or 410 is a card gone, left out. Any other row
    /// answered without its data is read alone, and fails the fetch if still
    /// unreadable: a card left out would be retired by a complete round.
    pub fn multiget_cards(&mut self, url: &Url, uris: &[&str]) -> Result<Vec<Card>, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = carddav_card_multiget(IO, url, Some(&auth), USER_AGENT, url.path(), uris);
        let fetched = self.client.run(url, coroutine)?;

        for entry in &fetched.unreadable {
            warn!("{url}: card {} unreadable: {:?}", entry.id, entry.status);
        }
        let mut alone = Vec::new();
        for id in alone_rows(&fetched.unreadable) {
            let read = self.read_card(url, id).map(|card| Card {
                id: id.to_string(),
                ..card
            });
            alone.extend(alone_read(url, id, read)?);
        }

        let mut cards: Vec<Card> = fetched.cards.into_iter().map(into_card).collect();
        for card in cards.iter_mut().filter(|card| maybe_lossy(&card.vcard)) {
            match self.read_card(url, &card.uri) {
                Ok(read) => {
                    let read = (read.vcard, read.vcard_base64);
                    keep_served(&mut card.vcard, &mut card.vcard_base64, read);
                }
                Err(err) => {
                    warn!(
                        "{url}: card {} not read as served: {}",
                        card.uri, err.message
                    )
                }
            }
        }
        cards.extend(alone);
        Ok(cards)
    }
}

/// Fills the properties an outgoing vCard's version requires.
///
/// iCloud and Fastmail reject a vCard 3.0 without `N`, which a contact
/// with only a display name lacks. A valid card is left untouched, and a
/// body that will not parse is sent as-is rather than dropped.
pub fn normalize_vcard(vcard: &str) -> Cow<'_, str> {
    match VcardCst::parse(vcard) {
        Ok(mut card) => Cow::Owned(card.fill_required().to_string()),
        Err(_) => Cow::Borrowed(vcard),
    }
}

/// An io-webdav addressbook as an [`Addressbook`].
///
/// The name defaults to the id, and the collection URL is rebuilt from
/// the home set and the id ([`collection_path`]): the last path segment of
/// a book under the home set, the path itself of one outside it.
fn into_addressbook(home_set: &Url, book: DavAddressbook) -> Addressbook {
    let mut url = home_set.clone();
    url.set_path(&collection_path(home_set.path(), &book.id));

    Addressbook {
        name: book.display_name.unwrap_or_else(|| book.id.clone()),
        id: book.id,
        url: url.to_string(),
        description: book.description,
        color: book.color,
        // NOTE: CardDAV states no default; io-webdav reads no RFC 3744
        // privileges, so writable.
        role: String::new(),
        writable: true,
    }
}

/// A created card under the name the server filed it by.
///
/// That is the name asked for or the `Location` answered: Google files
/// under its own, and the name asked for would make the delete 404 (read
/// as converged) and the next listing bring the card back.
fn into_created_card(created: CarddavCardCreateOk, vcard: &str) -> Card {
    Card {
        id: created.id.clone(),
        uri: created.id,
        etag: created.etag,
        vcard: vcard.to_string(),
        vcard_base64: None,
        books: Vec::new(),
    }
}

/// An io-webdav card entry as a [`Card`], its bytes kept as served
/// ([`served`]).
fn into_card(entry: CarddavCardEntry) -> Card {
    let (vcard, vcard_base64) = served(entry.data);
    Card {
        vcard,
        vcard_base64,
        id: entry.id.clone(),
        uri: entry.id,
        etag: entry.etag,
        books: Vec::new(),
    }
}
