//! # Trust tests
//!
//! The trust rules alone: the redirect chain of one request, the cleartext
//! rule on writes, signing in over TLS, the hrefs a server names.

use url::Url;

use crate::client::trust::*;

/// A download redirected on its own origin keeps the token, and a chain
/// that left the origin does not get it back when it returns.
#[test]
fn a_blob_download_keeps_the_token_on_its_origin_only() {
    let url = |text: &str| text.parse::<Url>().unwrap();
    let start = url("https://api.example.org/download/a1/b1");
    let mut chain = Redirects::new(&start, CrossOrigin::Anonymous);

    chain
        .follow(&start, &url("https://api.example.org/download/a1/b2"))
        .unwrap();
    assert!(chain.credentialed(), "its own origin");
    chain
        .follow(&start, &url("https://cdn.example.net/b2"))
        .unwrap();
    assert!(!chain.credentialed(), "a CDN");
    chain
        .follow(&start, &url("https://api.example.org/download/a1/b3"))
        .unwrap();
    assert!(!chain.credentialed(), "back on its origin, still without");
}

/// A chain is refused a hop past `MAX_REDIRECTS`, and any hop from https
/// to plain http, whatever the coroutine would do itself.
#[test]
fn a_chain_refuses_a_sixth_hop_and_a_hop_to_plain_http() {
    let start: Url = "https://dav.example.org/".parse().unwrap();
    let mut chain = Redirects::new(&start, CrossOrigin::Refuse);
    for _ in 0..MAX_REDIRECTS {
        chain.follow(&start, &start).unwrap();
    }
    let err = chain.follow(&start, &start).unwrap_err();
    assert!(
        err.message.contains("Too many redirects"),
        "{}",
        err.message
    );

    let mut chain = Redirects::new(&start, CrossOrigin::Anonymous);
    let clear: Url = "http://dav.example.org/".parse().unwrap();
    let err = chain.follow(&start, &clear).unwrap_err();
    assert!(err.message.contains("unencrypted"), "{}", err.message);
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

/// A plain stream a connect opened names no protocol: it carries no
/// credential of any until upgraded, and a resolver's query passes.
#[test]
fn a_plain_tcp_stream_carries_no_credential() {
    let tcp = "tcp://mail.example.org:587";
    let credentials: [&[u8]; 3] = [
        b"GET / HTTP/1.1\r\nAuthorization: Bearer t\r\n\r\n",
        b"A1 LOGIN jane secret\r\n",
        b"AUTH XOAUTH2 dXNlcj1q\r\n",
    ];

    for bytes in credentials {
        assert!(refuse_cleartext_credential(tcp, bytes, false).is_err());
        assert!(refuse_cleartext_credential(tcp, bytes, true).is_ok());
    }

    let query = b"\x00\x1d\x12\x34\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x05login\x03org\x00\x00\x0f\x00\x01";
    assert!(refuse_cleartext_credential("tcp://192.0.2.53:53", query, false).is_ok());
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
