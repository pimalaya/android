//! # CalDAV
//!
//! The calendar verbs of the [`Webdav`] backend: RFC 4791 calendars and
//! items over the WebDAV coroutines.
//!
//! The mirror of [`crate::contact::carddav`]: the same WebDAV walk
//! (well-known probe, current-user-principal, home-set, list) against
//! another collection type, so only the two reports differ.
//!
//! The enumeration takes the whole collection, not VEVENTs alone: a
//! `sync-collection` has no component filter, and the expander and the
//! entry page handle to-dos and journal entries like events.

use std::{collections::BTreeSet, pin::pin};

use io_free::io::Io;
use io_pim_discovery::{
    coroutine::Discovery,
    rfc6764::{service::DiscoveryDavService, well_known::discovery_dav_well_known_probe},
};
use io_webdav::{
    rfc4791::{
        calendar::{
            CALENDAR, CaldavCalendar as DavCalendar, home_set::caldav_calendar_home_set,
            list::caldav_calendar_list,
        },
        item::{
            CaldavItemEntry,
            create::{CaldavItemCreateOk, caldav_item_create},
            delete::caldav_item_delete,
            r#move::caldav_item_move,
            multiget::caldav_item_multiget,
            read::caldav_item_read,
            update::caldav_item_update,
        },
    },
    rfc4918::{
        RESOURCETYPE, SUPPORTED_REPORT_SET, WebdavMultistatus, collection_path,
        propfind::webdav_propfind,
    },
    rfc6578::sync_collection::{SYNC_COLLECTION, WebdavSyncCollectionOptions, WebdavSyncDelta},
};
use log::warn;
use percent_encoding::percent_decode_str;
use secrecy::SecretString;
use url::Url;

use crate::{
    calendar::{Calendar, Event, EventRef},
    client::{
        Client, Host, USER_AGENT,
        http::HttpWay,
        trust::trusted_href,
        webdav::{IO, Webdav, alone_read, alone_rows, keep_served, maybe_lossy, served},
    },
    error::{BridgeError, coroutine_error},
};

impl<H: Host> Webdav<'_, H> {
    /// Walks current-user-principal -> calendar-home-set -> list.
    ///
    /// Doubles as the connection check when a CalDAV account is added: any
    /// failure (TLS, auth, discovery walk) surfaces here.
    pub fn list_calendars(&mut self, base_url: &Url) -> Result<Vec<Calendar>, BridgeError> {
        let auth = self.auth.authorization()?;

        // NOTE: RFC 6764 5: a bare origin is not necessarily the context
        // root, so probe .well-known/caldav for the real one; no
        // redirect keeps the origin.
        let base_url = match base_url.path() {
            "" | "/" => {
                let io = Io::<Discovery>::new();
                let probe =
                    discovery_dav_well_known_probe(io, base_url, DiscoveryDavService::Caldav);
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
            .calendar_home_set(&principal, &auth)?
            .ok_or_else(|| "No calendar home set found".to_string())?;

        let coroutine =
            caldav_calendar_list(IO, &home_set, Some(&auth), USER_AGENT, home_set.path());
        let calendars: BTreeSet<DavCalendar> = self.client.run(&home_set, coroutine)?;

        Ok(calendars
            .into_iter()
            .map(|calendar| into_calendar(&home_set, calendar))
            .collect())
    }

    /// Lists the events of the calendar collection at `url`.
    ///
    /// Answers hrefs and ETags alone, from the cursor the last pass
    /// stored: a pass needs which events moved, and every body would send
    /// five hundred of them to report that none did. A token-less round
    /// checks collection capabilities before choosing REPORT or PROPFIND.
    pub fn sync_events(
        &mut self,
        url: &Url,
        sync_token: Option<&str>,
    ) -> Result<Option<WebdavSyncDelta>, BridgeError> {
        let mut opts = WebdavSyncCollectionOptions::default();
        if sync_token.is_none() {
            let auth = self.auth.authorization()?;
            let coroutine = webdav_propfind(
                IO,
                url,
                Some(&auth),
                USER_AGENT,
                url.path(),
                0,
                &[RESOURCETYPE, SUPPORTED_REPORT_SET],
            );
            let properties: WebdavMultistatus = self.client.run(url, coroutine)?;
            opts.fallback = collection_fallback(url, &properties)?;
        }
        self.sync_collection(url, sync_token, opts)
    }

    /// Batch-fetches the named events of the collection at `url`, via
    /// REPORT `calendar-multiget` (RFC 4791 section 7.9).
    ///
    /// A row answered 404 or 410 is an event gone, left out. Any other row
    /// answered without its data is read alone, and fails the fetch if still
    /// unreadable: an event left out would be retired by a complete round.
    pub fn multiget_events(&mut self, url: &Url, ids: &[&str]) -> Result<Vec<Event>, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = caldav_item_multiget(IO, url, Some(&auth), USER_AGENT, url.path(), ids);
        let fetched = self.client.run(url, coroutine)?;

        for entry in &fetched.unreadable {
            warn!("{url}: event {} unreadable: {:?}", entry.id, entry.status);
        }
        let mut alone = Vec::new();
        for id in alone_rows(&fetched.unreadable) {
            let coroutine = caldav_item_read(IO, url, Some(&auth), USER_AGENT, url.path(), id);
            let read = self.client.run(url, coroutine).map(|body| {
                let (ical, ical_base64) = served(body.data);
                Event {
                    id: id.to_string(),
                    etag: body.etag,
                    ical,
                    ical_base64,
                }
            });
            alone.extend(alone_read(url, id, read)?);
        }

        let mut events: Vec<Event> = fetched.items.into_iter().map(into_event).collect();
        for event in events.iter_mut().filter(|event| maybe_lossy(&event.ical)) {
            let coroutine =
                caldav_item_read(IO, url, Some(&auth), USER_AGENT, url.path(), &event.id);
            match self.client.run(url, coroutine) {
                Ok(body) => {
                    keep_served(&mut event.ical, &mut event.ical_base64, served(body.data));
                }
                Err(err) => {
                    warn!(
                        "{url}: event {} not read as served: {}",
                        event.id, err.message
                    )
                }
            }
        }
        events.extend(alone);
        Ok(events)
    }

    /// Replaces the object `id` at `url`, answering the new ETag if sent.
    ///
    /// Guarded by `if_match` when known: a blind PUT is how one client
    /// silently overwrites another's edit. A rejected precondition
    /// surfaces as the error it is.
    pub fn update_event(
        &mut self,
        url: &Url,
        id: &str,
        ical: &str,
        if_match: Option<&str>,
    ) -> Result<Option<String>, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = caldav_item_update(
            IO,
            url,
            Some(&auth),
            USER_AGENT,
            url.path(),
            id,
            ical.as_bytes().to_vec(),
            if_match,
        );

        Ok(self.client.run(url, coroutine)?.etag)
    }

    /// Creates the object `id` in the collection at `url`, answering the
    /// name the server filed it by ([`into_created_event`]) and its ETag.
    ///
    /// Guarded by `If-None-Match: *` (io-webdav): a `UID` collision is
    /// refused rather than silently overwriting what holds that name.
    pub fn create_event(
        &mut self,
        url: &Url,
        id: &str,
        ical: &str,
    ) -> Result<EventRef, BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine = caldav_item_create(
            IO,
            url,
            Some(&auth),
            USER_AGENT,
            url.path(),
            id,
            ical.as_bytes().to_vec(),
        );

        Ok(into_created_event(self.client.run(url, coroutine)?))
    }

    /// Moves the object `id` of the collection at `url` into the collection
    /// at `target` with WebDAV `MOVE` (RFC 4918 §9.9), guarded by `if_match`
    /// when known, answering the name it lands under and its ETag if sent.
    ///
    /// The member itself moves, so its `UID` never lives in two calendars:
    /// Fastmail refuses a create of a `UID` another of its calendars holds.
    /// `Overwrite: F` (io-webdav) refuses to replace what the target holds
    /// under that name. A target on another origin is refused here with a
    /// 501, as a move the server cannot do, rather than sent: the
    /// credential is this origin's.
    pub fn move_event(
        &mut self,
        url: &Url,
        id: &str,
        target: &Url,
        if_match: Option<&str>,
    ) -> Result<EventRef, BridgeError> {
        if url.origin() != target.origin() {
            return Err(BridgeError {
                message: format!("Cannot move {id} to another server"),
                status: Some(501),
                ..Default::default()
            });
        }

        let auth = self.auth.authorization()?;
        let coroutine = caldav_item_move(
            IO,
            url,
            Some(&auth),
            USER_AGENT,
            url.path(),
            id,
            target.path(),
            if_match,
        );
        let moved = self.client.run(url, coroutine)?;

        Ok(EventRef {
            id: moved.id,
            etag: moved.etag,
        })
    }

    /// Deletes the object `id` of the collection at `url`, guarded by
    /// `if_match` when known, as the update is.
    pub fn delete_event(
        &mut self,
        url: &Url,
        id: &str,
        if_match: Option<&str>,
    ) -> Result<(), BridgeError> {
        let auth = self.auth.authorization()?;
        let coroutine =
            caldav_item_delete(IO, url, Some(&auth), USER_AGENT, url.path(), id, if_match);
        self.client.run(url, coroutine)?;

        Ok(())
    }
}

impl<H: Host> Client<H> {
    /// PROPFIND the principal for `CALDAV:calendar-home-set`, on a server
    /// the credential may follow to ([`trusted_href`]).
    fn calendar_home_set(
        &mut self,
        principal: &Url,
        auth: &SecretString,
    ) -> Result<Option<Url>, BridgeError> {
        let coroutine = pin!(caldav_calendar_home_set(
            IO,
            principal,
            Some(auth),
            USER_AGENT,
            principal.path()
        ));
        let home = self
            .http(HttpWay::request(), coroutine)?
            .map_err(|err| coroutine_error(&err))?
            .body;
        home.map(|home| trusted_href(principal, home)).transpose()
    }
}

/// Whether the calendar at `url` is enumerated by the PROPFIND listing
/// rather than a `sync-collection` REPORT, read from its Depth 0
/// `properties`: the listing when the REPORT is not advertised (Mail.ru
/// refuses one it does not advertise).
///
/// The row naming `url` itself must answer 2xx as a calendar: a missing,
/// mismatched or refused one fails, never read as an empty calendar.
fn collection_fallback(url: &Url, properties: &WebdavMultistatus) -> Result<bool, BridgeError> {
    let collection = properties
        .responses
        .iter()
        .find(|entry| {
            url.join(&entry.href).is_ok_and(|href| {
                href.origin() == url.origin()
                    && percent_decode_str(href.path().trim_end_matches('/'))
                        .eq(percent_decode_str(url.path().trim_end_matches('/')))
            })
        })
        .ok_or_else(|| format!("No calendar capabilities returned for {url}"))?;
    if collection.status.is_some_and(|status| status / 100 != 2)
        || !collection.has_resource_type(RESOURCETYPE, CALENDAR)
    {
        return Err(BridgeError {
            message: format!("Cannot read calendar capabilities at {url}"),
            status: collection.status,
            ..Default::default()
        });
    }

    Ok(!collection
        .supported_reports()
        .contains(SYNC_COLLECTION.local))
}

/// An io-webdav calendar as a [`Calendar`], its URL rebuilt from the home set
/// and the id ([`collection_path`]): the last path segment of a calendar
/// under the home set, the path itself of one outside it (Google lists each
/// as `/caldav/v2/<calendar>/events/`).
fn into_calendar(home_set: &Url, calendar: DavCalendar) -> Calendar {
    let mut url = home_set.clone();
    url.set_path(&collection_path(home_set.path(), &calendar.id));

    Calendar {
        name: calendar.display_name.unwrap_or_else(|| calendar.id.clone()),
        id: calendar.id,
        url: url.to_string(),
        description: calendar.description,
        color: calendar.color,
        // NOTE: io-webdav reads neither RFC 6638's
        // schedule-default-calendar-URL nor RFC 3744 privileges yet: no
        // default, and writable.
        role: String::new(),
        writable: true,
        vtodo: vtodo_of(&calendar.components),
    }
}

/// Whether a calendar of this `supported-calendar-component-set` takes a
/// to-do: [`None`] for an empty set, which restricts nothing (RFC 4791
/// §5.2.3).
fn vtodo_of(components: &BTreeSet<String>) -> Option<bool> {
    (!components.is_empty()).then(|| {
        components
            .iter()
            .any(|component| component.eq_ignore_ascii_case("VTODO"))
    })
}

/// An io-webdav item entry as an [`Event`], its bytes kept as served
/// ([`served`]).
fn into_event(entry: CaldavItemEntry) -> Event {
    let (ical, ical_base64) = served(entry.data);
    Event {
        id: entry.id,
        etag: entry.etag,
        ical,
        ical_base64,
    }
}

/// A created object named as filed: the name asked for, or `Location`'s.
///
/// Google files an event under a name of its own: a binding kept on the
/// name asked for would delete with a 404, read as converged, and the
/// next listing would bring the event back.
fn into_created_event(created: CaldavItemCreateOk) -> EventRef {
    EventRef {
        id: created.id,
        etag: created.etag,
    }
}

#[cfg(test)]
mod tests {
    //! # CalDAV tests
    //!
    //! The choices the app makes over parsed WebDAV answers: how a calendar
    //! is enumerated, and the URL and kinds it is listed with.

    use io_webdav::rfc4918::{WebdavMultistatus, parse_multistatus};
    use url::Url;

    use crate::calendar::caldav::{DavCalendar, collection_fallback, into_calendar};

    const CALENDAR_URL: &str = "https://caldav.example.org/calendar/";

    const SYNC_REPORT: &str = "<D:supported-report><D:report>\
        <D:sync-collection/></D:report></D:supported-report>";

    /// A Depth 0 answer holding `rows`.
    fn multistatus(rows: &str) -> WebdavMultistatus {
        parse_multistatus(&format!(
            "<D:multistatus xmlns:D=\"DAV:\" xmlns:C=\"urn:ietf:params:xml:ns:caldav\">\
             {rows}</D:multistatus>"
        ))
        .unwrap()
    }

    /// The capabilities of the calendar at `href`, advertising `reports`.
    fn capabilities(href: &str, reports: &str) -> WebdavMultistatus {
        multistatus(&format!(
            "<D:response><D:href>{href}</D:href><D:propstat><D:prop>\
             <D:resourcetype><D:collection/><C:calendar/></D:resourcetype>\
             <D:supported-report-set>{reports}</D:supported-report-set>\
             </D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>"
        ))
    }

    /// A calendar not advertising `sync-collection` (Mail.ru) is listed by
    /// PROPFIND, which io-webdav sends without a token; the round is then
    /// a whole listing, read again in full the next time.
    #[test]
    fn calendars_without_collection_sync_are_listed_and_fetched_again() {
        let url: Url = CALENDAR_URL.parse().unwrap();

        assert!(collection_fallback(&url, &capabilities("/calendar/", "")).unwrap());
        assert!(collection_fallback(&url, &capabilities("/calendar", "")).unwrap());
        assert!(collection_fallback(&url, &capabilities(CALENDAR_URL, "")).unwrap());
    }

    /// A calendar advertising `sync-collection` keeps the REPORT, whose
    /// token io-webdav carries round to round.
    #[test]
    fn advertised_collection_sync_keeps_incremental_rounds() {
        let url: Url = CALENDAR_URL.parse().unwrap();
        let advertised = capabilities("/calendar/", SYNC_REPORT);

        assert!(!collection_fallback(&url, &advertised).unwrap());
    }

    /// Capabilities naming another collection, another server, none, a
    /// refused one or one that is no calendar fail: never an empty listing.
    #[test]
    fn missing_or_mismatched_capabilities_never_become_an_empty_calendar() {
        let url: Url = CALENDAR_URL.parse().unwrap();
        for href in ["/other/", "https://other.example.org/calendar/"] {
            assert!(
                collection_fallback(&url, &capabilities(href, "")).is_err(),
                "{href}"
            );
        }

        assert!(collection_fallback(&url, &multistatus("")).is_err());
        let refused = multistatus(
            "<D:response><D:href>/calendar/</D:href>\
             <D:status>HTTP/1.1 404 Not Found</D:status></D:response>",
        );
        let err = collection_fallback(&url, &refused).unwrap_err();
        assert_eq!(err.status, Some(404));
        let book = multistatus(
            "<D:response><D:href>/calendar/</D:href><D:propstat><D:prop>\
             <D:resourcetype><D:collection/></D:resourcetype></D:prop>\
             <D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>",
        );
        assert!(collection_fallback(&url, &book).is_err(), "no calendar");
    }

    /// Google lists every calendar outside the home set, as
    /// `/caldav/v2/<calendar>/events/`: io-webdav names it by that path,
    /// which its URL is, never the home set joined with it.
    #[test]
    fn a_calendar_outside_the_home_set_is_addressed_by_its_path() {
        let home: Url = "https://apidata.googleusercontent.com/caldav/v2/jane%40pimalaya.org/"
            .parse()
            .unwrap();
        let at = |id: &str| {
            into_calendar(
                &home,
                DavCalendar {
                    id: id.into(),
                    ..Default::default()
                },
            )
            .url
        };

        assert_eq!(
            at("/caldav/v2/team%40group.calendar.google.com/events"),
            "https://apidata.googleusercontent.com/caldav/v2/team%40group.calendar.google.com/events/",
        );
        assert_eq!(
            at("work"),
            "https://apidata.googleusercontent.com/caldav/v2/jane%40pimalaya.org/work/",
        );
    }

    #[test]
    fn a_calendar_states_whether_it_takes_tasks() {
        let home: Url = "https://caldav.example.org/dav/calendars/user/"
            .parse()
            .unwrap();
        let listed = |components: &[&str]| {
            into_calendar(
                &home,
                DavCalendar {
                    id: "work".into(),
                    components: components.iter().map(|c| c.to_string()).collect(),
                    ..Default::default()
                },
            )
            .vtodo
        };

        // NOTE: an events-only calendar refuses a VTODO PUT (Google answers
        // 403); no set stated restricts nothing (RFC 4791 §5.2.3).
        assert_eq!(listed(&["VEVENT"]), Some(false));
        assert_eq!(listed(&["VEVENT", "VTODO"]), Some(true));
        assert_eq!(listed(&[]), None);
    }
}
