//! # Network module
//!
//! The catalogue's net module, [`NetStreams`]: io-net's requests answered
//! over the native call's [`Wire`], each stream the transport's connection
//! on a URL, so the bridge opens no socket of its own.
//!
//! A stream opens by URL ([`NetUrlOpen`]), one per origin as the transport
//! keeps one connection per origin, the transport connecting on its first
//! byte. A `NetConnect`, what a protocol
//! library asks, opens one unthrottled: a plain TCP stream as a `tcp://`
//! URL (a DNS resolver's), a TLS one under the TLS scheme of its port
//! ([`tls_url`]), always on a connection of its own, so refused while
//! another is open on its origin. The transport offering no application
//! protocol, having one TLS setting and no local socket, a connect asking
//! any of them is refused ([`connect_url`]).
//!
//! A read asks the transport for at most the free space of the stream's
//! read buffer, read straight into it; the first octets of an HTTP answer,
//! which the throttling reads whole, go in as far as they fit, the rest
//! carried by the stream and served first by its next reads. Its deadline
//! is the transport's, so a read asking one of its own, a zero one
//! included, is refused rather than blocking past it. A TLS upgrade offers
//! no application protocol, so one asking any is refused. A failure of the
//! transport reaches the coroutine as a failed request whose source is the
//! [`BridgeError`] itself.
//!
//! The streams outlive the catalogue when the caller keeps their table
//! ([`Streams`]), as a session spanning native calls does. The transport
//! opening a connection again without a word, a connect's stream whose
//! connection failed or ended is gone ([`Link::Gone`]): its bytes are
//! refused until a connect opens it again, so nothing reaches a server
//! that greeted nobody.
//!
//! A close drops the transport's connection and what the stream carried:
//! the pump forgets the stream's read buffer as it hands the close out. A
//! stream opened again on an origin takes its handle back, so the open
//! forgets the bytes left unread on it; a stream a stopped run left out of
//! step has its connection dropped first, as its reply may still come.

use core::{cell::RefCell, mem};
use std::{collections::VecDeque, time::Duration};

use io_free::{
    app::{self, Serve},
    buffer::{Handle, HostBuffers},
    pump::Answer,
    slot::Route,
    vocab,
    vocab::{Fallible, Request, Yields},
};
use io_net::{
    NetAnswer, NetClose, NetError, NetIo, NetOpenIo, NetRead, NetSlot, NetTimeoutRefused, NetWrite,
    NetYield,
    connect::{NetConnect, NetConnectTo, NetEndpoint, NetOpen, NetProfile},
    datagram::{DatagramIo, NetBind, NetSendTo},
    tls::{NetTlsAccept, NetTlsUpgrade, NetTlsUpgradeParams},
    wait::NetWait,
};
use log::debug;
use url::Url;

use crate::{
    client::{Client, Host, StreamRead, trust::signs_in},
    error::BridgeError,
};

/// Why an application protocol is refused, over TLS from the first byte or
/// after an upgrade.
const NO_ALPN: &str = "The transport offers no application protocol over TLS";

/// Opens the transport's stream on a URL, whose scheme says whether it is
/// encrypted: the stream a coroutine reads and writes by its handle.
///
/// The same URL gives the same handle, its unread bytes dropped.
pub enum NetUrlOpen {}

/// The stream [`NetUrlOpen`] opens.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetUrlOpenParams {
    /// The URL the transport keys the connection by.
    pub url: String,
    /// Whether its bytes pass the throttling of HTTP
    /// ([`Client::http_write`], [`Client::http_read`]).
    pub throttled: bool,
}

impl Request for NetUrlOpen {
    type Params = NetUrlOpenParams;
    type Output<'a> = Result<Handle, NetError>;
}

impl Fallible for NetUrlOpen {
    type Error = NetError;

    fn fail<'a>(err: NetError) -> Self::Output<'a> {
        Err(err)
    }
}

impl Route for NetUrlOpen {
    type Slot = NetSlot;
}

vocab! {
    BridgeNet, BridgeNetYield, BridgeNetOutput {
        Net(group io_net::net_group),
        UrlOpen(NetUrlOpen),
    }
}

/// The native call's transport, as the net module reaches it.
pub trait Transport {
    /// Reads the next octets from `stream` into `into`, at most its length,
    /// or the first octets of an HTTP answer whole.
    fn stream_read(
        &mut self,
        stream: &NetStream,
        into: &mut [u8],
    ) -> Result<StreamRead, BridgeError>;

    /// Writes and flushes `bytes` to `stream`.
    fn stream_write(&mut self, stream: &NetStream, bytes: &[u8]) -> Result<(), BridgeError>;

    /// Drops the connection on `url`, the next use opening another.
    fn stream_close(&mut self, url: &str);

    /// Upgrades the plain stream on `url` to TLS in place (RFC 3207).
    fn stream_upgrade(&mut self, url: &str) -> Result<(), BridgeError>;

    /// Waits `delay`, failing when the app stops the call during the wait.
    fn pause(&mut self, delay: Duration) -> Result<(), BridgeError>;
}

/// Every byte through the client's transport policy: throttled streams by
/// HTTP's exchange, the others as they are.
impl<H: Host> Transport for Client<H> {
    fn stream_read(
        &mut self,
        stream: &NetStream,
        into: &mut [u8],
    ) -> Result<StreamRead, BridgeError> {
        match stream.throttled {
            true => self.http_read(&stream.url, into),
            false => self.read(&stream.url, into).map(StreamRead::Into),
        }
    }

    fn stream_write(&mut self, stream: &NetStream, bytes: &[u8]) -> Result<(), BridgeError> {
        match stream.throttled {
            true => self.http_write(&stream.url, bytes),
            false => self.write(&stream.url, bytes),
        }
    }

    fn stream_close(&mut self, url: &str) {
        self.reset(url)
    }

    fn stream_upgrade(&mut self, url: &str) -> Result<(), BridgeError> {
        self.starttls(url)
    }

    fn pause(&mut self, delay: Duration) -> Result<(), BridgeError> {
        self.host.sleep(delay)
    }
}

/// The view the net and time modules are built from: the native call's
/// transport and the streams open on it, lent for the catalogue's life.
pub struct Wire<'a> {
    transport: RefCell<&'a mut (dyn Transport + 'a)>,
    streams: RefCell<&'a mut Streams>,
}

impl<'a> Wire<'a> {
    /// Lends `transport` and the table of its `streams` to a catalogue.
    pub fn new(transport: &'a mut (dyn Transport + 'a), streams: &'a mut Streams) -> Self {
        Self {
            transport: RefCell::new(transport),
            streams: RefCell::new(streams),
        }
    }

    /// Waits `delay` on the transport ([`Transport::pause`]).
    pub fn pause(&self, delay: Duration) -> Result<(), BridgeError> {
        self.transport.borrow_mut().pause(delay)
    }
}

impl<'a> AsRef<Wire<'a>> for Wire<'a> {
    fn as_ref(&self) -> &Wire<'a> {
        self
    }
}

/// One stream of the transport: its URL, and how its bytes go.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct NetStream {
    /// The URL the transport keys the connection by.
    pub url: String,
    /// Whether its bytes pass the throttling of HTTP.
    pub throttled: bool,
}

/// The net module: the streams open on the native call's transport, one
/// handle per origin.
pub struct NetStreams<'a> {
    wire: &'a Wire<'a>,
}

/// The streams of the module, one per origin, apart from the transport: a
/// catalogue's own, or a session's, whose handles outlive the catalogue.
#[derive(Default)]
pub struct Streams {
    opened: Vec<Opened>,
    opening: Opening,
}

/// What the transport saw of the session the last connect opened, which
/// the failure of its opening does not tell.
#[derive(Clone, Debug, Default)]
pub struct Opening {
    /// Whether a sign-in went out, or was about to.
    pub signing: bool,
    /// The transport's own failure, if one ended it.
    pub failure: Option<BridgeError>,
}

/// How a stream holds the transport's connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Link {
    /// By its URL, the transport opening another whenever it has none.
    Url,
    /// As the one connection of a connect.
    Held,
    /// As a connect's connection that failed, ended or closed.
    Gone,
}

/// A stream of the module, by the origin it is keyed by.
struct Opened {
    origin: String,
    stream: NetStream,
    /// The octets of an answer read whole that the stream's reads did not
    /// hand yet.
    carry: VecDeque<u8>,
    /// How it holds its connection.
    link: Link,
}

impl Opened {
    /// Hands the octets the stream carries into `into`, as many as fit:
    /// none when it carries none.
    fn carried(&mut self, into: &mut [u8]) -> Option<usize> {
        if self.carry.is_empty() {
            return None;
        }
        let n = into.len().min(self.carry.len());
        for (to, from) in into.iter_mut().zip(self.carry.drain(..n)) {
            *to = from;
        }
        Some(n)
    }

    /// Hands what the transport read into `into`: an answer read whole as
    /// far as it fits, the rest carried for the next reads.
    fn hand(&mut self, read: StreamRead, into: &mut [u8]) -> usize {
        match read {
            StreamRead::Into(n) => n,
            StreamRead::Whole(bytes) => {
                let n = into.len().min(bytes.len());
                into[..n].copy_from_slice(&bytes[..n]);
                self.carry.extend(&bytes[n..]);
                n
            }
        }
    }
}

impl Streams {
    /// What the transport saw of the session last opened, taken.
    pub fn opening(&mut self) -> Opening {
        mem::take(&mut self.opening)
    }

    /// The handle of the stream on `url`'s origin, opened on its first use,
    /// its bytes then going by `url` and `throttled`.
    ///
    /// One handle per origin, as the transport keeps one connection per
    /// origin: a run walking many URLs of a server touches one stream.
    fn open(&mut self, url: &str, throttled: bool) -> Handle {
        let origin = origin(url);
        let at = self
            .opened
            .iter()
            .position(|opened| opened.origin == origin);
        let stream = NetStream {
            url: url.into(),
            throttled,
        };

        let at = match at {
            Some(at) => {
                self.opened[at].stream = stream;
                at
            }
            None => {
                self.opened.push(Opened {
                    origin,
                    stream,
                    carry: VecDeque::new(),
                    link: Link::Url,
                });
                self.opened.len() - 1
            }
        };

        Handle(at as u32)
    }

    /// Opens the stream on `url` as [`Self::open`] does, forgetting what it
    /// carried, with the URL whose connection to drop first: the stream's
    /// own when `out_of_step` tells a stopped run left it out of step, so
    /// the reply it may still get is never read as another's.
    fn reopen(
        &mut self,
        url: &str,
        throttled: bool,
        out_of_step: impl FnOnce(Handle) -> bool,
    ) -> (Handle, Option<String>) {
        let origin = origin(url);
        let at = self
            .opened
            .iter()
            .position(|opened| opened.origin == origin);

        let dropped = match at {
            Some(at) if out_of_step(Handle(at as u32)) => Some(self.opened[at].stream.url.clone()),
            _ => None,
        };

        let handle = self.open(url, throttled);
        let opened = &mut self.opened[handle.0 as usize];
        opened.carry.clear();
        opened.link = Link::Url;
        (handle, dropped)
    }

    /// Opens the TLS stream of a connect on `url`, whose connection the
    /// caller then drops: a connect is a stream of its own, in step.
    ///
    /// Refused while a connect's stream is open on the origin, which the
    /// two would share, unless `out_of_step` tells a stopped run left it
    /// out of step.
    fn connect(
        &mut self,
        url: &str,
        out_of_step: impl FnOnce(Handle) -> bool,
    ) -> Result<Handle, NetError> {
        let origin = origin(url);
        let at = self
            .opened
            .iter()
            .position(|opened| opened.origin == origin);

        if let Some(at) = at
            && self.opened[at].link == Link::Held
            && !out_of_step(Handle(at as u32))
        {
            return Err(failed(format!(
                "The transport keeps one connection per server, one is open to {origin}"
            )));
        }

        let handle = self.open(url, false);
        let opened = &mut self.opened[handle.0 as usize];
        opened.carry.clear();
        opened.link = Link::Held;
        Ok(handle)
    }

    /// Holds the connection of the TCP connect that opened `handle`.
    fn hold(&mut self, handle: Handle) {
        self.opened[handle.0 as usize].link = Link::Held;
    }

    /// The stream behind `handle`, refused once a connect's connection is
    /// gone: the transport would open another without a word.
    fn live(&mut self, handle: Handle) -> Result<&mut Opened, NetError> {
        let opened = self.get(handle)?;
        if opened.link == Link::Gone {
            let origin = &opened.origin;
            return Err(failed(format!("The connection to {origin} is gone")));
        }
        Ok(opened)
    }

    /// Keeps `failure` of the transport on `handle`'s stream, a connect's
    /// connection gone with it.
    fn lose(&mut self, handle: Handle, failure: &BridgeError) {
        let opened = &mut self.opened[handle.0 as usize];
        if opened.link == Link::Held {
            opened.link = Link::Gone;
            self.opening.failure = Some(failure.clone());
        }
    }

    /// The stream behind `handle`.
    fn get(&mut self, handle: Handle) -> Result<&mut Opened, NetError> {
        let opened = self.opened.get_mut(handle.0 as usize);
        opened.ok_or_else(|| failed(format!("No stream open as {}", handle.0)))
    }
}

impl NetStreams<'_> {
    /// Opens the stream on `url` ([`Streams::reopen`]), forgetting its read
    /// buffer and its out-of-step mark, the connection of a stream left
    /// out of step dropped first.
    fn reopen<B: HostBuffers>(&mut self, url: &str, throttled: bool, buffers: &mut B) -> Handle {
        let mut streams = self.wire.streams.borrow_mut();
        let (handle, dropped) = streams.reopen(url, throttled, |at| buffers.out_of_step(at));

        if let Some(dropped) = dropped {
            debug!("stream {} out of step, its connection dropped", handle.0);
            self.wire.transport.borrow_mut().stream_close(&dropped);
        }

        buffers.remove(handle);
        handle
    }

    /// Opens the stream of a connect: a TCP one as [`Self::reopen`] does, a
    /// TLS one on a new connection ([`Streams::connect`]).
    fn connect<B: HostBuffers>(
        &mut self,
        to: &NetConnectTo,
        buffers: &mut B,
    ) -> Result<Handle, NetError> {
        self.wire.streams.borrow_mut().opening = Opening::default();
        let url = connect_url(to)?;

        if !matches!(to.endpoint, NetEndpoint::Tls { .. }) {
            let handle = self.reopen(&url, false, buffers);
            self.wire.streams.borrow_mut().hold(handle);
            return Ok(handle);
        }

        let mut streams = self.wire.streams.borrow_mut();
        let handle = streams.connect(&url, |at| buffers.out_of_step(at))?;
        self.wire.transport.borrow_mut().stream_close(&url);
        buffers.remove(handle);
        Ok(handle)
    }

    /// Reads the next octets of `handle`'s stream into `into`, those it
    /// carries first: how many, zero at its end.
    ///
    /// The first octets of an HTTP answer come whole: what does not fit is
    /// carried. A connect's connection is gone once it failed or ended.
    fn read(&mut self, handle: Handle, into: &mut [u8]) -> Result<usize, NetError> {
        let mut streams = self.wire.streams.borrow_mut();
        let opened = streams.live(handle)?;

        if let Some(n) = opened.carried(into) {
            return Ok(n);
        }

        let mut transport = self.wire.transport.borrow_mut();
        let read = transport.stream_read(&opened.stream, into);
        let read = read.map_err(|err| {
            streams.lose(handle, &err);
            NetError::failed(err)
        })?;

        let opened = streams.get(handle)?;
        let n = opened.hand(read, into);
        if n == 0 && opened.link == Link::Held {
            opened.link = Link::Gone;
        }
        Ok(n)
    }

    /// Writes `bytes` to `handle`'s stream, a sign-in over a connect's
    /// connection noted ([`Opening::signing`]).
    fn write(&mut self, handle: Handle, bytes: &[u8]) -> Result<(), NetError> {
        let mut streams = self.wire.streams.borrow_mut();
        let signing = streams.opening.signing;
        let opened = streams.live(handle)?;

        let signs = !signing && opened.link == Link::Held && signs_in(bytes);
        let mut transport = self.wire.transport.borrow_mut();
        let written = transport.stream_write(&opened.stream, bytes);

        streams.opening.signing |= signs;
        written.map_err(|err| {
            streams.lose(handle, &err);
            NetError::failed(err)
        })
    }

    /// Upgrades a stream to TLS for its URL's host, which `params` must
    /// name, offering no application protocol.
    fn upgrade(&mut self, params: &NetTlsUpgradeParams) -> Result<(), NetError> {
        let mut streams = self.wire.streams.borrow_mut();
        let url = &streams.live(params.handle)?.stream.url;

        if let Some(err) = upgrade_refusal(url, params) {
            return Err(err);
        }

        let upgraded = self.wire.transport.borrow_mut().stream_upgrade(url);
        upgraded.map_err(|err| {
            streams.lose(params.handle, &err);
            NetError::failed(err)
        })
    }

    /// Drops `handle`'s connection and what the stream carried.
    fn close(&mut self, handle: Handle) -> Result<(), NetError> {
        let mut streams = self.wire.streams.borrow_mut();
        let opened = streams.get(handle)?;
        opened.carry.clear();
        if opened.link == Link::Held {
            opened.link = Link::Gone;
        }
        let url = &opened.stream.url;
        self.wire.transport.borrow_mut().stream_close(url);
        Ok(())
    }
}

/// The URL the transport opens a connect's stream by, or why it is refused
/// before the transport is asked: network settings other than the default,
/// an application protocol, or a local socket, none of which it has.
fn connect_url(to: &NetConnectTo) -> Result<String, NetError> {
    if to.profile != NetProfile::default() {
        return Err(failed("The transport has one set of network settings"));
    }

    match &to.endpoint {
        NetEndpoint::Tcp { host, port } => Ok(tcp_url(host, *port)),
        NetEndpoint::Tls { alpn, .. } if !alpn.is_empty() => Err(failed(NO_ALPN)),
        NetEndpoint::Tls { host, port, .. } => Ok(tls_url(host, *port)),
        NetEndpoint::Unix(_) => Err(failed("The transport opens no local socket")),
    }
}

/// Why a TLS upgrade of the stream on `url` is refused before the
/// transport is asked: a host other than the URL's (an IPv6 one compared
/// without its brackets), or any application protocol, which the transport
/// never offers.
fn upgrade_refusal(url: &str, params: &NetTlsUpgradeParams) -> Option<NetError> {
    let host = Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(String::from));

    if host.as_deref().map(bare) != Some(bare(&params.host)) {
        let name = &params.host;
        return Some(failed(format!(
            "TLS asked for `{name}`, the stream verifies {url}"
        )));
    }

    if !params.alpn.is_empty() {
        return Some(failed(NO_ALPN));
    }

    None
}

/// Why a read is refused before the transport is asked: a deadline of its
/// own, a zero one included, as the transport reads under its own alone.
fn read_refusal(timeout: Option<Duration>) -> Option<NetError> {
    timeout.map(|_| NetError::failed(NetTimeoutRefused))
}

impl<'a> app::Module<'a> for NetStreams<'a> {
    type Vocab = BridgeNet;
    type View = &'a Wire<'a>;

    fn new(wire: &'a Wire<'a>) -> Self {
        Self { wire }
    }
}

/// Serves the network over the transport: a stream by URL, a connect as
/// the URL of its endpoint ([`NetStreams::connect`]); the datagram, accept
/// and wait requests refused. A close leaves the read buffer to the pump;
/// an open forgets it, the handle being the origin's own
/// ([`NetStreams::reopen`]).
impl<V> Serve<BridgeNet, V> for NetStreams<'_>
where
    V: NetIo + NetOpenIo + DatagramIo + Yields<NetTlsAccept> + Yields<NetUrlOpen>,
{
    fn serve<B: HostBuffers>(&mut self, ask: BridgeNetYield, mut answer: Answer<'_, V, B>) {
        match ask {
            BridgeNetYield::UrlOpen(params) => {
                let handle = self.reopen(&params.url, params.throttled, answer.buffers());
                answer.reply(<V as Yields<NetUrlOpen>>::reply(Ok(handle)));
            }
            BridgeNetYield::Net(NetYield::Connect(to)) => {
                match self.connect(&to, answer.buffers()) {
                    Ok(handle) => answer.reply(<V as Yields<NetConnect>>::reply(Ok(handle))),
                    Err(err) => answer.fail::<NetConnect>(err),
                }
            }
            BridgeNetYield::Net(NetYield::Read(params)) => {
                let handle = params.handle;
                if let Some(err) = read_refusal(params.timeout) {
                    return answer.fail::<NetRead>(err);
                }
                let spare = match answer.spare(handle) {
                    Ok(spare) => spare,
                    Err(err) => return answer.fail::<NetRead>(err.into()),
                };
                match self.read(handle, spare) {
                    Ok(n) => answer.filled(handle, n),
                    Err(err) => answer.fail::<NetRead>(err),
                }
            }
            BridgeNetYield::Net(NetYield::Write(params)) => {
                let written = self.write(params.handle, &params.bytes);
                answer.reply(<V as Yields<NetWrite>>::reply(written));
            }
            BridgeNetYield::Net(NetYield::TlsUpgrade(params)) => match self.upgrade(&params) {
                Ok(()) => answer.reply(<V as Yields<NetTlsUpgrade>>::reply(Ok(()))),
                Err(err) => answer.fail::<NetTlsUpgrade>(err),
            },
            BridgeNetYield::Net(NetYield::Close(handle)) => {
                let closed = self.close(handle);
                answer.reply(<V as Yields<NetClose>>::reply(closed));
            }
            BridgeNetYield::Net(NetYield::Open(_)) => answer.fail::<NetOpen>(unserved()),
            BridgeNetYield::Net(NetYield::TlsAccept(_)) => answer.fail::<NetTlsAccept>(unserved()),
            BridgeNetYield::Net(NetYield::Bind(_)) => answer.fail::<NetBind>(unserved()),
            BridgeNetYield::Net(NetYield::SendTo(_)) => answer.fail::<NetSendTo>(unserved()),
            BridgeNetYield::Net(NetYield::Wait(_)) => answer.fail::<NetWait>(unserved()),
        }
    }
}

/// The module `app!` reads.
pub type Module<'a> = NetStreams<'a>;

/// Its slot: the network, which [`NetUrlOpen`] joins.
pub type Slot = NetSlot;

/// The origin the transport keys `url`'s connection by: its scheme, host
/// and port, any userinfo, path or query left out; `url` itself when it
/// does not parse.
fn origin(url: &str) -> String {
    let Ok(parsed) = Url::parse(url) else {
        return url.into();
    };

    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or_default();

    match parsed.port_or_known_default() {
        Some(port) => format!("{scheme}://{host}:{port}"),
        None => format!("{scheme}://{host}"),
    }
}

/// The URL the transport opens a plain TCP stream by, a resolver's say.
fn tcp_url(host: &str, port: u16) -> String {
    endpoint_url("tcp", host, port)
}

/// The URL the transport opens a TLS stream by.
///
/// A connect names no protocol and the transport encrypts its three TLS
/// schemes alike: the scheme the port is registered for keys the stream by
/// the origin of the account's own URL, `https` standing for any other.
fn tls_url(host: &str, port: u16) -> String {
    let scheme = match port {
        465 => "smtps",
        993 => "imaps",
        _ => "https",
    };

    endpoint_url(scheme, host, port)
}

/// The URL of `port` on `host`, an IPv6 one between brackets.
fn endpoint_url(scheme: &str, host: &str, port: u16) -> String {
    match host.contains(':') && !host.starts_with('[') {
        true => format!("{scheme}://[{host}]:{port}"),
        false => format!("{scheme}://{host}:{port}"),
    }
}

/// `host` without the brackets a URL puts around an IPv6 one.
fn bare(host: &str) -> &str {
    let inner = host.strip_prefix('[');
    let inner = inner.and_then(|host| host.strip_suffix(']'));
    inner.unwrap_or(host)
}

/// A failure of the bridge's own, as a coroutine reads it.
fn failed(message: impl Into<String>) -> NetError {
    NetError::failed(BridgeError::from(message.into()))
}

/// The failure of a request the transport has no way to serve.
fn unserved() -> NetError {
    failed("The transport serves streams by URL alone")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use io_free::buffer::Handle;
    use io_net::{
        NetError, NetTimeoutRefused,
        connect::{NetConnectTo, NetEndpoint, NetProfile},
        tls::NetTlsUpgradeParams,
    };

    use crate::{
        client::{
            StreamRead,
            net::{Link, Streams, connect_url, read_refusal, tcp_url, tls_url, upgrade_refusal},
        },
        error::{BridgeError, host_failure},
    };

    const URL: &str = "imaps://example.org";

    const HTTPS: &str = "https://example.org/";

    /// A read asking a deadline of its own, a zero one included, is refused
    /// before the transport is read, as io-net has a host say it; one asking
    /// none is let through.
    #[test]
    fn a_read_asking_a_timeout_is_refused_unread() {
        for timeout in [Duration::ZERO, Duration::from_secs(5)] {
            let Some(NetError::Failed(err)) = read_refusal(Some(timeout)) else {
                panic!("a read asking {timeout:?} is let through");
            };
            assert!(err.is::<NetTimeoutRefused>(), "{err:?}");
        }

        assert!(read_refusal(None).is_none());
    }

    /// A TLS upgrade asking an application protocol, or naming a host other
    /// than the stream's, is refused; one naming the stream's host alone
    /// goes to the transport.
    #[test]
    fn an_upgrade_asking_alpn_or_another_host_is_refused() {
        let params = |host: &str, alpn: &[&str]| NetTlsUpgradeParams {
            handle: Handle(0),
            host: host.into(),
            alpn: alpn.iter().map(|name| String::from(*name)).collect(),
        };

        let alpn = upgrade_refusal(URL, &params("example.org", &["http/1.1"]));
        let other = upgrade_refusal(URL, &params("example.com", &[]));

        assert!(host_failure(&alpn.expect("ALPN refused")).is_some());
        assert!(host_failure(&other.expect("another host refused")).is_some());
        assert!(upgrade_refusal(URL, &params("example.org", &[])).is_none());
    }

    /// The upgrade of a stream a connect opened to an IPv6 host names it as
    /// the connect did, without the brackets of its URL.
    #[test]
    fn an_upgrade_names_an_ipv6_host_without_brackets() {
        let params = |host: &str| NetTlsUpgradeParams {
            handle: Handle(0),
            host: host.into(),
            alpn: Vec::new(),
        };
        let url = tcp_url("2001:db8::25", 587);

        assert!(upgrade_refusal(&url, &params("2001:db8::25")).is_none());
        assert!(upgrade_refusal(&url, &params("[2001:db8::25]")).is_none());
        assert!(upgrade_refusal(&url, &params("2001:db8::26")).is_some());
    }

    /// A connect asking what the transport has not (an application
    /// protocol, a profile of its own, a local socket) is refused rather
    /// than opened without it.
    #[test]
    fn a_connect_asking_what_the_transport_lacks_is_refused() {
        let tls = |alpn: &[&str]| NetEndpoint::Tls {
            host: "example.org".into(),
            port: 993,
            alpn: alpn.iter().map(|name| String::from(*name)).collect(),
        };
        let url = |endpoint: NetEndpoint, profile: u32| {
            connect_url(&NetConnectTo {
                endpoint,
                profile: NetProfile(profile),
            })
        };

        let alpn = url(tls(&["imap"]), 0).expect_err("ALPN refused");
        let settings = url(tls(&[]), 1).expect_err("a profile refused");
        let socket = url(NetEndpoint::Unix("/run/mail".into()), 0).expect_err("a socket refused");

        for err in [&alpn, &settings, &socket] {
            assert!(host_failure(err).is_some(), "{err:?}");
        }
        assert_eq!(url(tls(&[]), 0).unwrap(), "imaps://example.org:993");
    }

    /// A TLS connect is keyed by the origin the account's own URL has in
    /// the transport, on the ports a mail or web server is registered for.
    #[test]
    fn a_tls_connect_is_keyed_by_the_scheme_of_its_port() {
        assert_eq!(
            tls_url("mail.example.org", 993),
            "imaps://mail.example.org:993"
        );
        assert_eq!(
            tls_url("mail.example.org", 465),
            "smtps://mail.example.org:465"
        );
        assert_eq!(tls_url("2001:db8::1", 443), "https://[2001:db8::1]:443");
        assert_eq!(
            tls_url("mail.example.org", 1993),
            "https://mail.example.org:1993"
        );
    }

    /// Two sessions never share the one connection of an origin: a second
    /// connect is refused until the first stream closes or falls out of
    /// step, then takes its handle back.
    #[test]
    fn a_second_connect_to_an_open_stream_is_refused() {
        let mut streams = Streams::default();
        let url = tls_url("mail.example.org", 993);
        let first = streams.connect(&url, |_| false).unwrap();

        let err = streams.connect(&url, |_| false).unwrap_err();
        assert!(host_failure(&err).is_some(), "{err:?}");
        assert_eq!(streams.connect(&url, |_| true).unwrap(), first);

        streams.get(first).unwrap().link = Link::Gone;
        assert_eq!(streams.connect(&url, |_| false).unwrap(), first);

        let other = tls_url("smtp.example.org", 465);
        assert_ne!(streams.connect(&other, |_| false).unwrap(), first);
    }

    /// A failure of the transport survives as the source of the coroutine's
    /// failure, its message and status whole.
    #[test]
    fn a_transport_failure_reaches_the_coroutine_whole() {
        let err = NetError::failed(BridgeError {
            message: "Connection reset".into(),
            status: Some(503),
            ..Default::default()
        });

        let failed = host_failure(&err).expect("the transport's error as the source");

        assert_eq!(failed.message, "Connection reset");
        assert_eq!(failed.status, Some(503));
    }

    /// A NetConnect to an IPv6 host becomes the bracketed tcp URL the
    /// transport keys its stream by.
    #[test]
    fn an_ipv6_resolver_is_reached_on_its_own_stream() {
        assert_eq!(tcp_url("2001:db8::53", 53), "tcp://[2001:db8::53]:53");
        assert_eq!(tcp_url("[2001:db8::53]", 53), "tcp://[2001:db8::53]:53");
        assert_eq!(tcp_url("192.0.2.53", 53), "tcp://192.0.2.53:53");
    }

    /// Twelve URLs of one server share one stream handle, so a run walking
    /// many URLs never runs out of streams; another origin gets its own.
    #[test]
    fn a_run_walking_many_urls_of_one_server_goes_through() {
        let mut streams = Streams::default();

        for at in 0..12 {
            let url = format!("https://dav.example.org/calendars/{at}/?sync={at}");
            assert_eq!(streams.open(&url, true), Handle(0));
        }

        assert_eq!(
            streams.open("https://dav.example.org:8443/", true),
            Handle(1)
        );
        assert_eq!(streams.open("https://example.org/", true), Handle(2));
        assert_eq!(
            streams.open("https://u@dav.example.org/x", false),
            Handle(0)
        );
    }

    /// An origin left out of step has its connection dropped before it
    /// opens again, so its late reply is never read as the next one's.
    #[test]
    fn a_stream_left_out_of_step_is_reset_before_it_opens_again() {
        let mut streams = Streams::default();
        let first = streams.open(URL, false);

        let (handle, dropped) = streams.reopen("imaps://example.org/INBOX", false, |at| {
            assert_eq!(at, first);
            true
        });

        assert_eq!(handle, first);
        assert_eq!(dropped.as_deref(), Some(URL));
    }

    /// A stream opened again in step keeps the transport's connection, and
    /// a first open has none to drop whatever it is asked.
    #[test]
    fn a_stream_in_step_opens_again_on_its_connection() {
        let mut streams = Streams::default();
        let (first, dropped) = streams.reopen(URL, false, |_| panic!("nothing open yet"));
        assert_eq!(dropped, None);

        let (handle, dropped) = streams.reopen(URL, false, |_| false);

        assert_eq!(handle, first);
        assert_eq!(dropped, None);
    }

    /// An HTTP answer read whole past the reader's buffer is handed out in
    /// slices, the rest carried and served first by the next reads.
    #[test]
    fn a_whole_answer_past_the_read_limit_is_read_through() {
        let answer: Vec<u8> = (0..200 * 1024).map(|at| at as u8).collect();
        let mut streams = Streams::default();
        let handle = streams.open(HTTPS, true);
        let opened = streams.get(handle).unwrap();

        let mut into = vec![0; 16 * 1024];
        let mut read = Vec::new();
        let n = opened.hand(StreamRead::Whole(answer.clone()), &mut into);
        read.extend_from_slice(&into[..n]);
        while let Some(n) = opened.carried(&mut into) {
            read.extend_from_slice(&into[..n]);
        }

        assert_eq!(n, 16 * 1024);
        assert_eq!(read, answer);
        assert_eq!(opened.hand(StreamRead::Into(7), &mut into), 7);
    }

    /// The octets of a whole answer a stream did not hand yet are dropped
    /// when its origin opens again: the next request reads its own answer.
    #[test]
    fn a_stream_opened_again_drops_what_it_carried() {
        let mut streams = Streams::default();
        let handle = streams.open(HTTPS, true);
        let mut into = [0; 4];
        let first = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789";
        streams
            .get(handle)
            .unwrap()
            .hand(StreamRead::Whole(first.to_vec()), &mut into);

        let (handle, _) = streams.reopen(HTTPS, true, |_| false);

        assert_eq!(streams.get(handle).unwrap().carried(&mut into), None);
    }
}
