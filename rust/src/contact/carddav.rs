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
use url::Url;
use vcard::tree::cst::VcardCst;

use crate::{
    client::{
        Host, USER_AGENT,
        webdav::{IO, Webdav, gone_row, is_gone, maybe_lossy, served, unreadable},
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

        let mut alone = Vec::new();
        for entry in &fetched.unreadable {
            log::warn!("{url}: card {} unreadable: {:?}", entry.id, entry.status);
            if gone_row(entry.status) {
                continue;
            }
            match self.read_card(url, &entry.id) {
                Ok(card) => alone.push(Card {
                    id: entry.id.clone(),
                    ..card
                }),
                Err(err) if is_gone(&err) => {}
                Err(err) => return Err(unreadable(url, &entry.id, err)),
            }
        }

        let mut cards: Vec<Card> = fetched.cards.into_iter().map(into_card).collect();
        for card in cards.iter_mut().filter(|card| maybe_lossy(&card.vcard)) {
            match self.read_card(url, &card.uri) {
                Ok(read) if read.vcard_base64.is_some() => {
                    card.vcard = read.vcard;
                    card.vcard_base64 = read.vcard_base64;
                }
                Ok(_) => {}
                Err(err) => {
                    log::warn!(
                        "{url}: card {} not read as served: {}",
                        card.uri,
                        err.message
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

#[cfg(test)]
mod tests {
    //! The CardDAV create over a canned reply: the card is kept under the
    //! name the server filed it by, which is what a later delete addresses.

    use crate::{
        client::{
            Auth, Client,
            fake::{FakeOnce, FakeRequest, FakeResponse, FakeServer},
            webdav::Webdav,
        },
        contact::carddav::*,
    };

    /// Runs a create against one reply, answering the request line and the
    /// card the bridge keeps.
    fn create(name: &str, reply: &str) -> (String, Card) {
        let base: Url = "https://www.googleapis.com/".parse().unwrap();
        let mut client = Client::new(FakeOnce::new(reply));
        let coroutine = carddav_card_create(
            IO,
            &base,
            None,
            USER_AGENT,
            "/carddav/v1/principals/google@pimalaya.org/lists/default/",
            name,
            b"BEGIN:VCARD\r\nEND:VCARD\r\n".to_vec(),
        );
        let created = client.run(&base, coroutine).unwrap();

        let line = String::from_utf8(client.host.written.clone()).unwrap();
        let line = line.lines().next().unwrap().to_owned();

        (
            line,
            into_created_card(created, "BEGIN:VCARD\r\nEND:VCARD\r\n"),
        )
    }

    /// Google files the card under a name of its own and says so: that name
    /// is the card's, so its delete reaches it rather than a 404.
    #[test]
    fn a_card_google_files_elsewhere_is_kept_under_googles_name() {
        let (line, card) = create(
            "3f2a.vcf",
            "HTTP/1.1 201 Created\r\n\
             Location: https://www.googleapis.com/carddav/v1/principals/google@pimalaya.org/lists/default/c7e1d\r\n\
             ETag: \"e-1\"\r\n\
             Content-Length: 0\r\n\r\n",
        );

        assert!(line.contains("/lists/default/3f2a.vcf "), "{line}");
        assert_eq!(card.uri, "c7e1d");
        assert_eq!(card.id, "c7e1d");
        assert_eq!(card.etag.as_deref(), Some("e-1"));
    }

    /// A server keeping the name asked for files the card under it, whole:
    /// the name already carries its extension, so none is added.
    #[test]
    fn a_card_filed_as_asked_is_kept_under_the_name_asked() {
        let (_, card) = create(
            "3f2a.vcf",
            "HTTP/1.1 201 Created\r\nETag: \"e-1\"\r\nContent-Length: 0\r\n\r\n",
        );

        assert_eq!(card.uri, "3f2a.vcf");
        assert_eq!(card.id, "3f2a.vcf");
    }

    /// A card read whole crosses as the bytes its server sent, a Latin-1
    /// one (vCard 2.1) included, beside the text the phone is shown: the
    /// multistatus is read as UTF-8 by io-webdav, so the card is read again
    /// by GET, whose bytes the server answers as stored.
    #[test]
    fn a_card_read_whole_keeps_the_bytes_served() {
        let served = b"BEGIN:VCARD\r\nVERSION:2.1\r\nUID:u1\r\nFN:Ren\xe9\r\nEND:VCARD\r\n";
        let mut body = b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\
            <d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:carddav\">\
            <d:response><d:href>/book/c1.vcf</d:href><d:propstat><d:prop>\
            <d:getetag>\"e1\"</d:getetag><c:address-data>"
            .to_vec();
        body.extend_from_slice(served);
        body.extend_from_slice(
            b"</c:address-data></d:prop><d:status>HTTP/1.1 200 OK</d:status>\
            </d:propstat></d:response></d:multistatus>",
        );
        let answer = FakeResponse {
            status: 207,
            headers: Vec::new(),
            content_type: "application/xml; charset=utf-8",
            body,
            lost: false,
            cut: false,
        };
        let resource = FakeResponse {
            status: 200,
            body: served.to_vec(),
            ..answer.clone()
        };
        let mut client = Client::new(FakeServer::new(move |request: &FakeRequest| match request
            .method
            .as_str()
        {
            "GET" => resource.clone(),
            _ => answer.clone(),
        }));
        let mut dav = Webdav {
            client: &mut client,
            auth: Auth::Bearer("token"),
        };
        let url: Url = "https://dav.example.com/book/".parse().unwrap();

        let cards = dav.multiget_cards(&url, &["c1.vcf"]).unwrap();

        let card = serde_json::to_value(&cards[0]).unwrap();
        let encoded = card["vcardBase64"].as_str().unwrap_or_default();
        assert_eq!(crate::mail::unbase64(encoded).unwrap(), served);
        assert!(card["vcard"].as_str().unwrap().contains("FN:Ren\u{fffd}"));
    }

    /// A multiget answered row by row: `c1.vcf` whole, `c2.vcf` refused
    /// (403) and `c3.vcf` gone (404), `c2.vcf` then read alone with `get`.
    fn multiget_refusing_one(get: FakeResponse) -> Result<Vec<Card>, BridgeError> {
        let rows = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\
            <d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:carddav\">\
            <d:response><d:href>/book/c1.vcf</d:href><d:propstat><d:prop>\
            <d:getetag>\"e1\"</d:getetag><c:address-data>BEGIN:VCARD\r\nVERSION:3.0\r\n\
            UID:c1\r\nFN:One\r\nEND:VCARD\r\n</c:address-data></d:prop>\
            <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
            <d:response><d:href>/book/c2.vcf</d:href>\
            <d:status>HTTP/1.1 403 Forbidden</d:status></d:response>\
            <d:response><d:href>/book/c3.vcf</d:href>\
            <d:status>HTTP/1.1 404 Not Found</d:status></d:response>\
            </d:multistatus>";
        let answer = FakeResponse {
            status: 207,
            content_type: "application/xml; charset=utf-8",
            body: rows.as_bytes().to_vec(),
            ..FakeResponse::empty(207)
        };
        let mut client = Client::new(FakeServer::new(move |request: &FakeRequest| match request
            .method
            .as_str()
        {
            "GET" => {
                assert_eq!(request.path, "/book/c2.vcf", "only the refused row");
                get.clone()
            }
            _ => answer.clone(),
        }));
        let mut dav = Webdav {
            client: &mut client,
            auth: Auth::Bearer("token"),
        };
        let url: Url = "https://dav.example.com/book/".parse().unwrap();
        dav.multiget_cards(&url, &["c1.vcf", "c2.vcf", "c3.vcf"])
    }

    /// A row the server refused is read alone: a member it did not answer
    /// as gone is never left out, so a complete round never retires it.
    #[test]
    fn a_multiget_row_refused_is_read_alone() {
        let card = FakeResponse {
            content_type: "text/vcard",
            body: b"BEGIN:VCARD\r\nVERSION:3.0\r\nUID:c2\r\nFN:Two\r\nEND:VCARD\r\n".to_vec(),
            ..FakeResponse::empty(200)
        };

        let cards = multiget_refusing_one(card).unwrap();

        let uris: Vec<&str> = cards.iter().map(|card| card.uri.as_str()).collect();
        assert_eq!(uris, ["c1.vcf", "c2.vcf"], "the 404 alone is gone");
        assert!(cards[1].vcard.contains("FN:Two"));
    }

    /// A row still unreadable alone fails the read, which fails the round.
    #[test]
    fn a_multiget_row_unreadable_alone_fails_the_read() {
        let refused = multiget_refusing_one(FakeResponse::empty(403));

        assert!(refused.is_err(), "the member would be retired");
    }

    /// Reads `c1.vcf`, then updates it with its first answer lost, over a
    /// server keeping its connections open when `keep_alive`, `read` first
    /// when `read_first`; answers the update and the methods sent.
    fn update_lost_once(
        keep_alive: bool,
        read_first: bool,
    ) -> (Result<Option<String>, BridgeError>, Vec<String>) {
        let mut puts = 0;
        let mut server =
            FakeServer::new(move |request: &FakeRequest| match request.method.as_str() {
                "GET" => FakeResponse {
                    content_type: "text/vcard",
                    body: b"BEGIN:VCARD\r\nVERSION:3.0\r\nUID:c1\r\nEND:VCARD\r\n".to_vec(),
                    ..FakeResponse::empty(200)
                },
                _ => {
                    puts += 1;
                    match puts {
                        1 => FakeResponse::lost(),
                        _ => FakeResponse {
                            headers: vec![("ETag".into(), "\"e2\"".into())],
                            ..FakeResponse::empty(204)
                        },
                    }
                }
            });
        server.keep_alive = keep_alive;
        let mut client = Client::new(server);
        let mut dav = Webdav {
            client: &mut client,
            auth: Auth::Bearer("token"),
        };
        let url: Url = "https://dav.example.com/book/".parse().unwrap();
        if read_first {
            dav.read_card(&url, "c1.vcf").unwrap();
        }
        let vcard = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:c1\r\nFN:One\r\nEND:VCARD\r\n";
        let updated = dav.update_card(&url, "c1.vcf", vcard, Some("\"e1\""));
        let methods = client.host.requests.iter().map(|r| r.method.clone());

        (updated, methods.collect())
    }

    /// A card write whose answer a reused connection lost is sent again
    /// once on a new one, the transport policy of client/throttle.rs kept
    /// through the HTTP pump.
    #[test]
    fn a_card_write_lost_on_a_reused_connection_is_sent_again_once() {
        let (updated, methods) = update_lost_once(true, true);

        assert_eq!(updated.unwrap().as_deref(), Some("e2"));
        assert_eq!(methods, ["GET", "PUT", "PUT"]);
    }

    /// A card write whose answer a fresh connection lost is not sent again:
    /// the server answered it, by closing, and may have applied it.
    #[test]
    fn a_card_write_lost_on_a_fresh_connection_is_not_sent_again() {
        let (updated, methods) = update_lost_once(true, false);

        assert!(updated.is_err());
        assert_eq!(methods, ["PUT"]);
    }

    /// A sync-collection naming members by absolute hrefs, one on another
    /// server and one over plain `http`, and a card read for each of them.
    fn absolute_hrefs(request: &FakeRequest) -> FakeResponse {
        match request.method.as_str() {
            "REPORT" => FakeResponse {
                content_type: "application/xml; charset=utf-8",
                body: b"<?xml version=\"1.0\" encoding=\"utf-8\"?>\
                    <d:multistatus xmlns:d=\"DAV:\">\
                    <d:response><d:href>https://evil.example.org/book/c8.vcf</d:href>\
                    <d:propstat><d:prop><d:getetag>\"e8\"</d:getetag></d:prop>\
                    <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
                    <d:response><d:href>http://dav.example.com/book/c9.vcf</d:href>\
                    <d:propstat><d:prop><d:getetag>\"e9\"</d:getetag></d:prop>\
                    <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>\
                    <d:sync-token>t1</d:sync-token></d:multistatus>"
                    .to_vec(),
                ..FakeResponse::empty(207)
            },
            _ => FakeResponse {
                content_type: "text/vcard",
                body: b"BEGIN:VCARD\r\nVERSION:3.0\r\nUID:c\r\nEND:VCARD\r\n".to_vec(),
                ..FakeResponse::empty(200)
            },
        }
    }

    /// Members a server names by absolute hrefs, on another server or over
    /// plain `http`, are read by their resource names on the configured
    /// collection: the credential never leaves its origin.
    #[test]
    fn a_member_named_on_another_origin_is_read_on_the_configured_one() {
        let mut client = Client::new(FakeServer::new(absolute_hrefs));
        let account = crate::account::Account {
            base_url: "https://dav.example.com/",
            backend: crate::account::Backend::Carddav,
            auth: Auth::Bearer("token"),
            zone: "",
        };
        let collection = "https://dav.example.com/book/";

        let delta = crate::contact::Contacts {
            client: &mut client,
            account: &account,
        }
        .sync_cards(collection, None)
        .unwrap();
        let url: Url = collection.parse().unwrap();
        let mut dav = Webdav {
            client: &mut client,
            auth: Auth::Bearer("token"),
        };
        for card in &delta.changed {
            dav.read_card(&url, &card.uri).unwrap();
        }

        let uris: Vec<&str> = delta.changed.iter().map(|card| card.uri.as_str()).collect();
        assert_eq!(uris, ["c8.vcf", "c9.vcf"]);
        assert_eq!(client.host.requests.len(), 3);
        for request in &client.host.requests {
            assert_eq!(request.url, collection, "{} on its stream", request.method);
            assert_eq!(request.header("Host"), Some("dav.example.com"));
            assert!(request.path.starts_with("/book/"), "{}", request.path);
        }
    }
}
