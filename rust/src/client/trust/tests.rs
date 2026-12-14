//! # Trust tests
//!
//! The [`super`] rules over a scripted server: redirects refused, a CDN
//! download followed without the token, the cleartext rule on writes.

use std::{collections::VecDeque, pin::pin};

use io_free::io::Io;
use io_http::coroutine::Http;
use io_webdav::rfc5397::current_user_principal::webdav_current_user_principal;
use secrecy::SecretString;
use url::Url;

use crate::client::trust::*;
use crate::client::{
    Auth, Client, Host, USER_AGENT, fake::hand, http::HttpWay, jmap::Jmap, webdav::Webdav,
};

/// A server answering each request with the next scripted answer.
struct Scripted {
    answers: VecDeque<Vec<u8>>,
    pending: Vec<u8>,
    /// Every request written, with the URL it went to.
    writes: Vec<(String, String)>,
}

impl Scripted {
    fn new(answers: &[&str]) -> Self {
        Self {
            answers: answers
                .iter()
                .map(|answer| answer.as_bytes().to_vec())
                .collect(),
            pending: Vec::new(),
            writes: Vec::new(),
        }
    }

    fn authorized(&self, index: usize) -> bool {
        self.writes[index]
            .1
            .to_ascii_lowercase()
            .contains("\r\nauthorization:")
    }
}

impl Host for Scripted {
    fn read(&mut self, _url: &str, into: &mut [u8]) -> Result<usize, BridgeError> {
        Ok(hand(&mut self.pending, into))
    }

    fn write(&mut self, url: &str, bytes: &[u8]) -> Result<(), BridgeError> {
        self.writes
            .push((url.to_string(), String::from_utf8_lossy(bytes).into_owned()));
        self.pending = self.answers.pop_front().unwrap_or_default();
        Ok(())
    }

    fn begin(&mut self, _url: &str) -> bool {
        false
    }

    fn settle(&mut self, _url: &str) {}

    fn reset(&mut self, _url: &str) {}

    fn starttls(&mut self, _url: &str) -> Result<(), BridgeError> {
        Err("Unscripted".into())
    }

    fn serve(&mut self, _request: &str) -> Result<String, BridgeError> {
        Err("Unscripted".into())
    }
}

fn moved(location: &str) -> String {
    format!("HTTP/1.1 301 Moved Permanently\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n")
}

/// A multistatus naming the principal.
fn principal_found() -> String {
    let body = "<?xml version=\"1.0\"?><d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/</d:href>\
    <d:propstat><d:prop><d:current-user-principal><d:href>/principals/jane/</d:href>\
    </d:current-user-principal></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat>\
    </d:response></d:multistatus>";
    format!(
        "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// The principal PROPFIND of a DAV account, signed in with a password.
fn principal(client: &mut Client<Scripted>) -> Result<Option<Url>, BridgeError> {
    let start: Url = "https://dav.example.org/".parse().unwrap();
    let auth = Auth::Basic {
        login: "jane",
        password: "secret",
    }
    .authorization()?;
    let io = Io::<Http>::new();
    let coroutine = pin!(webdav_current_user_principal(
        io,
        &start,
        Some(&auth),
        USER_AGENT
    ));
    let found = client.http(HttpWay::request(), coroutine)?;
    found
        .map(|found| found.body)
        .map_err(|err| crate::error::coroutine_error(&err))
}

/// A redirect on the same server keeps the credential.
#[test]
fn a_redirect_on_the_same_server_keeps_the_credential() {
    let mut client = Client::new(Scripted::new(&[&moved("/dav/"), &principal_found()]));

    let found = principal(&mut client).unwrap();

    assert_eq!(
        found.unwrap().as_str(),
        "https://dav.example.org/principals/jane/"
    );
    assert_eq!(client.host.writes.len(), 2);
    assert_eq!(client.host.writes[1].0, "https://dav.example.org/dav/");
    assert!(client.host.authorized(1));
}

/// A redirect from https to http is refused before anything is sent.
///
/// io-http refuses it before asking the bridge, so the error is the
/// library's unexpected redirect.
#[test]
fn a_redirect_to_plain_http_is_refused() {
    let mut client = Client::new(Scripted::new(&[&moved("http://dav.example.org/")]));

    let err = principal(&mut client).unwrap_err();

    assert!(
        err.message.contains("unexpected redirect to http://"),
        "{}",
        err.message
    );
    assert_eq!(client.host.writes.len(), 1);
}

/// A credentialed DAV request is not followed to another server.
#[test]
fn a_dav_redirect_to_another_server_is_refused() {
    let mut client = Client::new(Scripted::new(&[&moved("https://evil.example/")]));

    let err = principal(&mut client).unwrap_err();

    assert!(err.message.contains("another server"), "{}", err.message);
    assert_eq!(client.host.writes.len(), 1);
}

/// A server redirecting to itself stops the chain after the bound.
#[test]
fn an_endless_redirect_stops_after_five_hops() {
    let looping = moved("https://dav.example.org/");
    let mut client = Client::new(Scripted::new(&[looping.as_str(); 8]));

    let err = principal(&mut client).unwrap_err();

    assert!(
        err.message.contains("unexpected redirect"),
        "{}",
        err.message
    );
    assert_eq!(client.host.writes.len(), MAX_REDIRECTS + 1);
}

/// A JMAP download answered from a CDN is followed, without the token.
#[test]
fn a_blob_download_follows_a_cdn_without_the_token() {
    let mut client = Client::new(Scripted::new(&[
        "HTTP/1.1 302 Found\r\nLocation: https://cdn.example.net/b1?sig=x\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nblob",
    ]));
    let start: Url = "https://api.example.org/download/a1/b1".parse().unwrap();
    let auth = SecretString::from("Bearer token");

    let out = Jmap {
        client: &mut client,
        session_url: start.clone(),
        auth: Auth::Bearer("token"),
    }
    .download(&start, &auth)
    .unwrap();

    assert_eq!(out, b"blob");
    assert!(client.host.authorized(0));
    assert_eq!(client.host.writes[1].0, "https://cdn.example.net/b1?sig=x");
    assert!(!client.host.authorized(1));
    assert!(!client.host.writes[1].1.contains("token"));
}

/// A download redirected on its own origin keeps the token, and a chain
/// that left the origin does not get it back when it returns.
#[test]
fn a_blob_download_keeps_the_token_on_its_origin_only() {
    let mut client = Client::new(Scripted::new(&[
        "HTTP/1.1 302 Found\r\nLocation: /download/a1/b2\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: https://cdn.example.net/b2\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 302 Found\r\nLocation: https://api.example.org/download/a1/b3\r\nContent-Length: 0\r\n\r\n",
        "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nblob",
    ]));
    let start: Url = "https://api.example.org/download/a1/b1".parse().unwrap();
    let auth = SecretString::from("Bearer token");

    let out = Jmap {
        client: &mut client,
        session_url: start.clone(),
        auth: Auth::Bearer("token"),
    }
    .download(&start, &auth)
    .unwrap();

    assert_eq!(out, b"blob");
    assert_eq!(
        client.host.writes[1].0,
        "https://api.example.org/download/a1/b2"
    );
    assert!(client.host.authorized(1));
    assert!(!client.host.authorized(2));
    assert_eq!(
        client.host.writes[3].0,
        "https://api.example.org/download/a1/b3"
    );
    assert!(!client.host.authorized(3));
}

/// A download redirected without end stops after the bound, its hops off
/// the credential's origin included.
///
/// io-jmap stops the sixth redirect itself, at the same bound as the
/// bridge's chain, so the error is the library's unexpected redirect.
#[test]
fn an_endless_download_redirect_stops_after_five_hops() {
    let looping = moved("https://cdn.example.net/b1");
    let mut client = Client::new(Scripted::new(&[looping.as_str(); 12]));
    let start: Url = "https://api.example.org/download/a1/b1".parse().unwrap();
    let auth = SecretString::from("Bearer token");

    let err = Jmap {
        client: &mut client,
        session_url: start.clone(),
        auth: Auth::Bearer("token"),
    }
    .download(&start, &auth)
    .unwrap_err();

    assert!(
        err.message.contains("unexpected redirect"),
        "{}",
        err.message
    );
    assert_eq!(client.host.writes.len(), MAX_REDIRECTS + 1);
}

/// Even without its token, a download is not followed to plain http.
///
/// io-jmap refuses it before asking the bridge, so the error is the
/// library's unexpected redirect.
#[test]
fn a_blob_download_is_not_followed_to_plain_http() {
    let mut client = Client::new(Scripted::new(&[&moved("http://cdn.example.net/b1")]));
    let start: Url = "https://api.example.org/download/a1/b1".parse().unwrap();
    let auth = SecretString::from("Bearer token");

    let err = Jmap {
        client: &mut client,
        session_url: start.clone(),
        auth: Auth::Bearer("token"),
    }
    .download(&start, &auth)
    .unwrap_err();

    assert!(
        err.message.contains("unexpected redirect to http://"),
        "{}",
        err.message
    );
    assert_eq!(client.host.writes.len(), 1);
}

/// The session resource is not followed to another server.
#[test]
fn a_jmap_session_redirect_to_another_server_is_refused() {
    let mut client = Client::new(Scripted::new(&[&moved(
        "https://evil.example/jmap/session",
    )]));
    let start: Url = "https://api.example.org/jmap/session".parse().unwrap();

    let err = Jmap {
        client: &mut client,
        session_url: start.clone(),
        auth: Auth::Bearer("token"),
    }
    .check_session()
    .unwrap_err();

    assert!(err.message.contains("another server"), "{}", err.message);
    assert_eq!(client.host.writes.len(), 1);
}

/// A credential never goes out unencrypted, whatever the protocol.
///
/// The same bytes pass on a TLS scheme, as a plain request carrying none.
#[test]
fn credentials_are_refused_an_unencrypted_connection() {
    let request =
        b"PROPFIND / HTTP/1.1\r\nHost: dav.example.org\r\nAuthorization: Basic amFuZTpz\r\n\r\n";
    let err = refuse_cleartext_credential("http://dav.example.org/", request, false).unwrap_err();
    assert_eq!(
        err.message,
        "Refused to send credentials unencrypted to http://dav.example.org"
    );
    assert!(refuse_cleartext_credential("https://dav.example.org/", request, false).is_ok());
    let anonymous = b"GET /.well-known/carddav HTTP/1.1\r\nHost: example.org\r\n\r\n";
    assert!(refuse_cleartext_credential("http://example.org/", anonymous, false).is_ok());

    let login = b"A1 AUTHENTICATE PLAIN\r\n";
    let imap = "imap://jane%40example.org@mail.example.org:143";
    let err = refuse_cleartext_credential(imap, login, false).unwrap_err();
    assert_eq!(
        err.message,
        "Refused to send credentials unencrypted to imap://mail.example.org:143"
    );
    assert!(refuse_cleartext_credential(imap, b"a login jane secret\r\n", false).is_err());
    assert!(refuse_cleartext_credential(imap, b"A0 CAPABILITY\r\n", false).is_ok());
    assert!(refuse_cleartext_credential("imaps://mail.example.org", login, false).is_ok());

    let auth = b"AUTH PLAIN AGphbmUAcw==\r\n";
    let smtp = "smtp://smtp.example.org:587";
    assert!(refuse_cleartext_credential(smtp, auth, false).is_err());
    assert!(refuse_cleartext_credential(smtp, auth, true).is_ok());
    assert!(refuse_cleartext_credential(smtp, b"EHLO localhost\r\n", false).is_ok());
}

/// Signing in is refused on a scheme unencrypted before the credential.
#[test]
fn signing_in_requires_tls() {
    for url in [
        "https://dav.example.org/",
        "imaps://mail.example.org",
        "smtps://smtp.example.org",
        "smtp://smtp.example.org:587",
    ] {
        assert!(require_tls(url).is_ok(), "{url}");
    }
    assert_eq!(
        require_tls("imap://mail.example.org:143")
            .unwrap_err()
            .message,
        "Refused to sign in unencrypted to imap://mail.example.org:143"
    );
    assert!(require_tls("http://dav.example.org/").is_err());
}

/// A server-named href is followed on its origin and its site's siblings.
///
/// Over https only, never to another site or under a public suffix.
#[test]
fn a_server_named_href_stays_on_the_server() {
    let check = |base: &str, href: &str| {
        trusted_href(&base.parse().unwrap(), href.parse().unwrap()).is_ok()
    };

    assert!(check(
        "https://dav.example.org/",
        "https://dav.example.org/p/"
    ));
    assert!(check(
        "https://caldav.icloud.com/",
        "https://p42-caldav.icloud.com/123/calendars/"
    ));
    assert!(!check(
        "https://dav.example.org/",
        "https://evil.example/p/"
    ));
    assert!(!check(
        "https://dav.example.org/",
        "http://dav.example.org/p/"
    ));
    assert!(!check(
        "https://dav.example.org/",
        "https://example.org.evil.net/"
    ));
    assert!(!check("https://example.co.uk/", "https://evil.co.uk/"));
    assert!(!check("https://example.org/", "https://evil.org/"));
}

/// An OAuth endpoint is https, a loopback one aside.
#[test]
fn oauth_endpoints_require_https() {
    let check = |url: &str| require_https(&url.parse().unwrap(), "token endpoint");

    assert!(check("https://auth.example.org/token").is_ok());
    assert!(check("http://127.0.0.1:8080/token").is_ok());
    assert!(check("http://localhost/token").is_ok());
    assert_eq!(
        check("http://auth.example.org/token").unwrap_err(),
        "Refused token endpoint http://auth.example.org: http is not https"
    );
}

/// One answer carrying authorization server metadata.
fn metadata(issuer: &str, token_endpoint: &str) -> String {
    let body = serde_json::json!({
        "issuer": issuer,
        "authorization_endpoint": "https://as.example.org/auth",
        "token_endpoint": token_endpoint,
    })
    .to_string();
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    )
}

/// Metadata is used only when it names the issuer asked, every URL of it
/// https (RFC 8414 section 3.3): both well-known documents are refused.
#[test]
fn oauth_metadata_is_the_issuers_own() {
    let issuer: Url = "https://as.example.org".parse().unwrap();
    let fetch = |answer: String| {
        let mut client = Client::new(Scripted::new(&[&answer, &answer]));
        let fetched = client.oauth_server_metadata(&issuer);
        (fetched, client.host.writes.len())
    };

    let own = metadata("https://as.example.org", "https://as.example.org/token");
    let (fetched, requests) = fetch(own);
    assert_eq!(fetched.unwrap().issuer, issuer);
    assert_eq!(requests, 1);

    let other = metadata("https://evil.example", "https://as.example.org/token");
    let (fetched, requests) = fetch(other);
    let err = fetched.unwrap_err();
    assert!(err.message.contains("another issuer"), "{}", err.message);
    assert_eq!(requests, 2);

    let clear = metadata("https://as.example.org", "http://as.example.org/token");
    let err = fetch(clear).0.unwrap_err();
    assert!(err.message.contains("is not https"), "{}", err.message);
}

/// No metadata is asked of a cleartext issuer, a loopback one included.
#[test]
fn oauth_metadata_is_not_fetched_in_clear() {
    let mut client = Client::new(Scripted::new(&[]));
    let issuer: Url = "http://127.0.0.1:8080/as".parse().unwrap();

    let err = client.oauth_server_metadata(&issuer).unwrap_err();

    assert_eq!(
        err.message,
        "Refused issuer http://127.0.0.1:8080: http is not https"
    );
    assert!(client.host.writes.is_empty());
}

/// A listing cut short is refused, never read as a shorter one.
#[test]
fn a_dav_listing_that_is_not_whole_is_refused() {
    let listing = |body: &str| {
        let answer = format!(
            "HTTP/1.1 207 Multi-Status\r\nContent-Type: application/xml\r\n\
             Content-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let mut client = Client::new(Scripted::new(&[&answer]));
        let url: Url = "https://dav.example.org/books/jane/".parse().unwrap();
        let auth = Auth::Basic {
            login: "jane",
            password: "secret",
        };
        let mut dav = Webdav {
            client: &mut client,
            auth,
        };
        dav.list_cards(&url).map(|cards| cards.len())
    };
    let card = |name: &str| {
        format!(
            "<d:response><d:href>/books/jane/{name}.vcf</d:href><d:propstat><d:prop>\
             <d:getetag>\"1\"</d:getetag><c:address-data>BEGIN:VCARD\r\nVERSION:4.0\r\n\
             FN:{name}\r\nEND:VCARD\r\n</c:address-data></d:prop>\
             <d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>"
        )
    };
    let whole = format!(
        "<d:multistatus xmlns:d=\"DAV:\" xmlns:c=\"urn:ietf:params:xml:ns:carddav\">\
         {}{}</d:multistatus>",
        card("ana"),
        card("bo")
    );

    assert_eq!(listing(&whole).unwrap(), 2);
    let cut = &whole[..whole.len() - "</d:multistatus>".len() - 20];
    assert!(listing(cut).is_err(), "a cut document lists nothing");
    assert!(listing("<html><body>Sign in</body></html>").is_err());
    assert!(listing("").is_err());
}
