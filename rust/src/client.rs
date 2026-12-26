//! # Client
//!
//! One native call's [`Client`] over the app's [`Host`]: the transport
//! policy every byte passes through, and the plumbing domains share.
//!
//! A native call builds a client, runs one operation and drops it, the
//! Java transport owning the sockets (one per origin, TLS included) and
//! the bridge naming the URL each yield wants. [`net`] is the catalogue's
//! net module over it ([`Client::app`]), [`http`] runs io-http's exchanges,
//! [`throttle`] paces and retries HTTP, [`trust`] guards credentials and
//! redirects.
//!
//! [`webdav`], [`msgraph`] and [`jmap`] hold the backends serving several
//! domains, each domain adding its verbs in its own file.

pub mod http;
pub mod jmap;
pub mod msgraph;
pub mod net;
#[cfg(test)]
pub mod script;
pub mod throttle;
pub mod trust;
pub mod webdav;

use std::{collections::HashSet, time::Duration};

use io_http::{rfc6750::bearer::HttpAuthBearer, rfc7617::basic::HttpAuthBasic};
use log::debug;
use percent_encoding::percent_decode_str;
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use serde_json::{from_str, to_string};
use url::Url;

use crate::{
    client::{throttle::Exchange, trust::refuse_cleartext_credential},
    error::BridgeError,
};

/// The `User-Agent` of every WebDAV request and of the discovery walk.
pub const USER_AGENT: &str = concat!("pimalaya-android/", env!("CARGO_PKG_VERSION"));

/// How many of the last octets written a client keeps ([`Client::written`]).
pub const WRITTEN_TAIL: usize = 5;

/// How a request proves who sends it.
#[derive(Clone, Copy)]
pub enum Auth<'a> {
    /// A login and its password: HTTP Basic, SASL PLAIN or LOGIN.
    Basic { login: &'a str, password: &'a str },
    /// An OAuth 2.0 access token.
    Bearer(&'a str),
}

impl<'a> Auth<'a> {
    /// The credential as Java hands it over, an empty login meaning a token.
    pub fn new(login: &'a str, password: &'a str) -> Self {
        if login.is_empty() {
            Self::Bearer(password)
        } else {
            Self::Basic { login, password }
        }
    }

    /// The password or the token, for the token-only backends (Graph, Google).
    pub fn secret(&self) -> &'a str {
        match *self {
            Self::Basic { password, .. } => password,
            Self::Bearer(token) => token,
        }
    }

    /// The whole `Authorization` value: Basic (RFC 7617) for a login and
    /// its password, Bearer (RFC 6750) for a token.
    ///
    /// A login holding a colon is refused: RFC 7617 section 2 ends the
    /// user-id at the first one.
    pub fn authorization(&self) -> Result<SecretString, BridgeError> {
        let value = match *self {
            Self::Basic { login, password } => {
                let password = SecretString::from(password);
                let basic = HttpAuthBasic::new(login, password);
                basic.map_err(|err| err.to_string())?.to_authorization()
            }
            Self::Bearer(token) => return Ok(Self::bearer(token)),
        };
        Ok(SecretString::from(value))
    }

    /// The Bearer (RFC 6750) `Authorization` value of `token`.
    pub fn bearer(token: &str) -> SecretString {
        SecretString::from(HttpAuthBearer::new(token).to_authorization())
    }
}

/// The most octets one read asks of the transport.
pub const READ_CHUNK: usize = 16 * 1024;

/// What one read of a stream handed.
#[derive(Debug, Eq, PartialEq)]
pub enum StreamRead {
    /// This many octets, read into the caller's buffer, zero at the end.
    Into(usize),
    /// The first octets of an HTTP answer, read whole to tell whether it
    /// is throttled ([`Client::http_read`]), maybe past the caller's
    /// buffer; empty at the end.
    Whole(Vec<u8>),
}

/// What the bridge asks of the app: its sockets and its store.
pub trait Host {
    /// Reads the next octets from the stream open on `url` into `into`,
    /// at most its length: how many came, zero at its end.
    fn read(&mut self, url: &str, into: &mut [u8]) -> Result<usize, BridgeError>;

    /// Writes and flushes bytes to the stream open on `url`.
    fn write(&mut self, url: &str, bytes: &[u8]) -> Result<(), BridgeError>;

    /// Opens a new HTTP request on `url`'s origin, answering if reused.
    ///
    /// The transport drops a connection whose last answer was not read to
    /// its end; reused means the request goes out on one that served another.
    fn begin(&mut self, url: &str) -> bool;

    /// Marks the answer on `url`'s connection read to its end.
    fn settle(&mut self, url: &str);

    /// Drops `url`'s connection, the next use opening another.
    fn reset(&mut self, url: &str);

    /// Upgrades the URL's plain stream to TLS in place (RFC 3207).
    ///
    /// The handshake verifies the URL's host.
    fn starttls(&mut self, url: &str) -> Result<(), BridgeError>;

    /// One request to the app's `OfflineDriver`, JSON in, JSON out.
    fn serve(&mut self, request: &str) -> Result<String, BridgeError>;

    /// Waits `delay`, failing when the app stops the call during the wait.
    fn sleep(&mut self, delay: Duration) -> Result<(), BridgeError>;
}

/// One native call's client over the [`Host`] serving its I/O.
///
/// It also carries the HTTP request in flight and the time spent waiting
/// on throttling servers ([`throttle`]), both per native call.
pub struct Client<H> {
    pub host: H,
    exchange: Exchange,
    waited: Duration,
    /// The Gmail account paced under, once a request went: one per mail call.
    gmail_pace: Option<String>,
    /// Whether someone waits on this call: its Gmail requests skip the queue.
    pub urgent: bool,
    /// The URLs STARTTLS upgraded ([`Self::starttls`]), open to credentials.
    upgraded: Vec<String>,
    /// The last octets asked written, at most [`WRITTEN_TAIL`], whatever the
    /// stream: a final line split over two writes seen whole.
    written: Vec<u8>,
}

/// Keeps in `tail` the last [`WRITTEN_TAIL`] octets of what it held
/// followed by `bytes`.
fn keep_tail(tail: &mut Vec<u8>, bytes: &[u8]) {
    tail.extend_from_slice(&bytes[bytes.len().saturating_sub(WRITTEN_TAIL)..]);
    let excess = tail.len().saturating_sub(WRITTEN_TAIL);
    tail.drain(..excess);
}

/// Parses an absolute URL off the JNI wire.
pub fn parse_url(raw: &str) -> Result<Url, BridgeError> {
    Url::parse(raw).map_err(|err| format!("Invalid URL `{raw}`: {err}").into())
}

impl<H: Host> Client<H> {
    /// Wraps the host for one native call.
    pub fn new(host: H) -> Self {
        Self {
            host,
            exchange: Exchange::default(),
            waited: Duration::ZERO,
            gmail_pace: None,
            urgent: false,
            upgraded: Vec::new(),
            written: Vec::new(),
        }
    }
}

/// Transport policy, which every byte read or written passes through.
impl<H: Host> Client<H> {
    /// Reads the next octets from the stream open on `url` into `into`:
    /// how many came, zero at its end.
    ///
    /// A failure drops the connection ([`Self::reset`]), so the next use
    /// opens another rather than talking on a dead or desynced one.
    pub fn read(&mut self, url: &str, into: &mut [u8]) -> Result<usize, BridgeError> {
        let read = self.host.read(url, into);
        if read.is_err() {
            self.reset(url);
        }
        read
    }

    /// Writes and flushes bytes to `url`'s stream, dropping it on failure.
    ///
    /// Every byte sent comes through here, so this is where a credential
    /// is refused an unencrypted connection ([`refuse_cleartext_credential`]).
    pub fn write(&mut self, url: &str, bytes: &[u8]) -> Result<(), BridgeError> {
        let upgraded = self.upgraded.iter().any(|done| done == url);
        refuse_cleartext_credential(url, bytes, upgraded)?;

        keep_tail(&mut self.written, bytes);

        let written = self.host.write(url, bytes);
        if written.is_err() {
            self.reset(url);
        }
        written
    }

    /// The last octets asked written, at most [`WRITTEN_TAIL`]: what a
    /// failed run handed over last.
    pub fn written(&self) -> &[u8] {
        &self.written
    }

    /// Drops `url`'s connection, the next use opening another.
    pub fn reset(&mut self, url: &str) {
        self.upgraded.retain(|done| done != url);
        debug!(
            "connection to {} reset",
            url.split('?').next().unwrap_or(url)
        );
        self.host.reset(url);
    }

    /// Upgrades the URL's plain stream to TLS in place (RFC 3207).
    ///
    /// The handshake verifies the URL's host.
    pub fn starttls(&mut self, url: &str) -> Result<(), BridgeError> {
        self.host.starttls(url)?;
        self.upgraded.push(url.to_string());
        Ok(())
    }
}

/// What a mail step asks the app's store.
impl<H: Host> Client<H> {
    /// Which of `ids` the store holds. Fails outside a step.
    ///
    /// Asked of `OfflineDriver.serve` as `{"op": "held", "handles"}`,
    /// answered `{"held"}`, once per listed page: no step carries every
    /// handle the account holds.
    pub fn held(&mut self, ids: &[String]) -> Result<HashSet<String>, BridgeError> {
        if ids.is_empty() {
            return Ok(HashSet::new());
        }
        let request = to_string(&HeldRequest {
            handles: ids,
            op: "held",
        })
        .map_err(|err| err.to_string())?;
        let reply = self.host.serve(&request)?;

        let reply: HeldReply = from_str(&reply).map_err(|err| err.to_string())?;
        if let Some(error) = reply.error {
            return Err(error.into());
        }
        Ok(reply.held.into_iter().collect())
    }
}

/// The `held` request to the store's driver.
#[derive(Serialize)]
struct HeldRequest<'a> {
    handles: &'a [String],
    op: &'static str,
}

/// The answer to a `held` request: the handles held, or the failure.
#[derive(Deserialize)]
struct HeldReply {
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    held: Vec<String>,
}

/// The user a token signs in as, from the URL's userinfo (RFC 5092 3.2).
///
/// A token carries no login and SASL `XOAUTH2` wants one: the connection
/// flow writes the address into the stored URL, so the credential stays
/// the bare token every other protocol sends.
pub fn url_user(url: &str) -> Result<String, BridgeError> {
    let url = Url::parse(url).map_err(|err| format!("Invalid endpoint URL `{url}`: {err}"))?;
    let user = percent_decode_str(url.username()).decode_utf8_lossy();

    if user.is_empty() {
        return Err(format!(
            "No user to sign in to {} with a token",
            url.origin().ascii_serialization()
        )
        .into());
    }

    Ok(user.into_owned())
}

#[cfg(test)]
mod tests {
    use crate::{client::keep_tail, contact::carddav::normalize_vcard};

    /// A final dot split across writes still ends what the client wrote, so
    /// a send lost past it reads as handed over.
    #[test]
    fn a_final_dot_split_across_writes_hands_the_message_over() {
        let mut tail = Vec::new();
        keep_tail(&mut tail, b"Subject: x\r\n\r\nhi\r\n");
        keep_tail(&mut tail, b".\r\n");
        assert_eq!(tail, b"\r\n.\r\n");
        keep_tail(&mut tail, b"QUIT\r\n");
        assert_eq!(tail, b"UIT\r\n");
    }

    #[test]
    fn url_user_decodes_the_userinfo_an_address_was_written_into() {
        use crate::client::url_user;

        assert_eq!(
            url_user("imaps://alice%40example.com@outlook.office365.com:993").unwrap(),
            "alice@example.com"
        );
        assert!(url_user("smtp://smtp.office365.com:587").is_err());
    }

    /// A vCard 3.0 lacking `N` gets one; vcard-rs covers the injection.
    ///
    /// A valid card round-trips and unparseable input passes through.
    #[test]
    fn normalize_vcard_supplies_the_mandatory_n() {
        use std::borrow::Cow;

        let missing = "BEGIN:VCARD\r\nVERSION:3.0\r\nUID:x\r\nFN:Only\r\nEND:VCARD\r\n";
        assert!(normalize_vcard(missing).contains("N:;;;;\r\n"));

        let with_n = "BEGIN:VCARD\r\nVERSION:3.0\r\nN:Doe;Jane;;;\r\nFN:Jane\r\nEND:VCARD\r\n";
        assert_eq!(&*normalize_vcard(with_n), with_n);

        assert!(matches!(normalize_vcard("not a vcard"), Cow::Borrowed(_)));
    }
}
