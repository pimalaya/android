//! # Network module
//!
//! The catalogue's net module, [`NetStreams`]: io-net's requests answered
//! over the native call's [`Wire`], each stream the transport's connection
//! on a URL, so the bridge opens no socket of its own.
//!
//! A stream opens by URL ([`NetUrlOpen`], or [`NetStreams::open`]), one per
//! origin as the transport keeps one connection per origin, the
//! transport connecting on its first byte; a `NetConnect` opens a plain TCP
//! stream alone, a DNS resolver's. A read asks the transport for at most
//! the free space of the stream's read buffer, read straight into it; the
//! first octets of an HTTP answer, which the throttling reads whole, go in
//! as far as they fit, the rest carried by the stream and served first by
//! its next reads. Its deadline is the transport's, so a read asking one of
//! its own, a zero one included, is refused rather than blocking past it.
//! A TLS upgrade offers no application protocol, so one asking any is
//! refused. A failure of the transport reaches the coroutine as a failed
//! request whose source is the [`BridgeError`] itself.
//!
//! A close drops the transport's connection and what the stream carried:
//! the pump forgets the stream's read buffer as it hands the close out. A
//! stream opened again on an origin takes its handle back, so the open
//! forgets the bytes left unread on it; a stream a stopped run left out of
//! step has its connection dropped first, as its reply may still come.

use core::cell::RefCell;
use std::collections::VecDeque;

use io_free::{
    app::{self, Serve},
    buffer::{Handle, HostBuffers},
    pump::Answer,
    slot::Route,
    vocab,
    vocab::{Fallible, Request, Yields},
};
use io_net::{
    NetAnswer, NetClose, NetError, NetIo, NetOpenIo, NetRead, NetSlot, NetWrite, NetYield,
    connect::{NetConnect, NetConnectTo, NetEndpoint, NetOpen},
    datagram::{DatagramIo, NetBind, NetSendTo},
    tls::{NetTlsAccept, NetTlsUpgrade, NetTlsUpgradeParams},
    wait::NetWait,
};
use url::Url;

use crate::{
    client::{Client, Host, StreamRead},
    error::BridgeError,
};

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
}

/// The view the net module is built from: the native call's transport,
/// lent for the catalogue's life.
pub struct Wire<'a> {
    transport: RefCell<&'a mut (dyn Transport + 'a)>,
}

impl<'a> Wire<'a> {
    /// Lends `transport` to a catalogue.
    pub fn new(transport: &'a mut (dyn Transport + 'a)) -> Self {
        Self {
            transport: RefCell::new(transport),
        }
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
    streams: Vec<Opened>,
}

/// A stream of the module, by the origin it is keyed by.
struct Opened {
    origin: String,
    stream: NetStream,
    /// The octets of an answer read whole that the stream's reads did not
    /// hand yet.
    carry: VecDeque<u8>,
}

impl NetStreams<'_> {
    /// The handle of the stream on `url`'s origin, opened on its first use,
    /// its bytes then going by `url` and `throttled`.
    ///
    /// One handle per origin, as the transport keeps one connection per
    /// origin: a run walking many URLs of a server touches one stream.
    pub fn open(&mut self, url: &str, throttled: bool) -> Handle {
        let origin = origin(url);
        let at = self
            .streams
            .iter()
            .position(|opened| opened.origin == origin);
        let stream = NetStream {
            url: url.into(),
            throttled,
        };

        let at = match at {
            Some(at) => {
                self.streams[at].stream = stream;
                at
            }
            None => {
                self.streams.push(Opened {
                    origin,
                    stream,
                    carry: VecDeque::new(),
                });
                self.streams.len() - 1
            }
        };

        Handle(at as u32)
    }

    /// Opens the stream on `url` as [`Self::open`] does, forgetting what it
    /// held: its read buffer, its out-of-step mark and what it carried.
    ///
    /// A stream a stopped run left out of step has its connection dropped
    /// first, so the reply it may still get is never read as another's.
    fn reopen<B: HostBuffers>(&mut self, url: &str, throttled: bool, buffers: &mut B) -> Handle {
        let origin = origin(url);
        let at = self
            .streams
            .iter()
            .position(|opened| opened.origin == origin);

        if let Some(at) = at
            && buffers.out_of_step(Handle(at as u32))
        {
            log::debug!("stream {at} out of step, its connection dropped");
            let _ = self.close(Handle(at as u32));
        }

        let handle = self.open(url, throttled);
        self.streams[handle.0 as usize].carry.clear();
        buffers.remove(handle);
        handle
    }

    /// The stream behind `handle`.
    fn opened(&mut self, handle: Handle) -> Result<&mut Opened, NetError> {
        let opened = self.streams.get_mut(handle.0 as usize);
        opened.ok_or_else(|| failed(format!("No stream open as {}", handle.0)))
    }

    /// The stream behind `handle`.
    fn stream(&self, handle: Handle) -> Result<&NetStream, NetError> {
        let stream = self
            .streams
            .get(handle.0 as usize)
            .map(|opened| &opened.stream);
        stream.ok_or_else(|| failed(format!("No stream open as {}", handle.0)))
    }

    /// Reads the next octets of `handle`'s stream into `into`, those it
    /// carries first: how many, zero at its end.
    ///
    /// The first octets of an HTTP answer come whole: what does not fit is
    /// carried.
    fn read(&mut self, handle: Handle, into: &mut [u8]) -> Result<usize, NetError> {
        let wire = self.wire;
        let opened = self.opened(handle)?;

        if !opened.carry.is_empty() {
            let n = into.len().min(opened.carry.len());
            for (to, from) in into.iter_mut().zip(opened.carry.drain(..n)) {
                *to = from;
            }
            return Ok(n);
        }

        let read = wire
            .transport
            .borrow_mut()
            .stream_read(&opened.stream, into);
        match read.map_err(NetError::failed)? {
            StreamRead::Into(n) => Ok(n),
            StreamRead::Whole(bytes) => {
                let n = into.len().min(bytes.len());
                into[..n].copy_from_slice(&bytes[..n]);
                opened.carry.extend(&bytes[n..]);
                Ok(n)
            }
        }
    }

    /// Writes `bytes` to `handle`'s stream.
    fn write(&self, handle: Handle, bytes: &[u8]) -> Result<(), NetError> {
        let stream = self.stream(handle)?;
        let written = self.wire.transport.borrow_mut().stream_write(stream, bytes);
        written.map_err(NetError::failed)
    }

    /// Upgrades a stream to TLS for its URL's host, which `params` must
    /// name, offering no application protocol.
    fn upgrade(&self, params: &NetTlsUpgradeParams) -> Result<(), NetError> {
        let url = &self.stream(params.handle)?.url;
        let host = Url::parse(url)
            .ok()
            .and_then(|url| url.host_str().map(String::from));

        if host.as_deref() != Some(params.host.as_str()) {
            let name = &params.host;
            return Err(failed(format!(
                "TLS asked for `{name}`, the stream verifies {url}"
            )));
        }

        if !params.alpn.is_empty() {
            return Err(failed(
                "The transport offers no application protocol over TLS",
            ));
        }

        let upgraded = self.wire.transport.borrow_mut().stream_upgrade(url);
        upgraded.map_err(NetError::failed)
    }

    /// Drops `handle`'s connection and what the stream carried.
    fn close(&mut self, handle: Handle) -> Result<(), NetError> {
        let wire = self.wire;
        let opened = self.opened(handle)?;
        opened.carry.clear();
        wire.transport.borrow_mut().stream_close(&opened.stream.url);
        Ok(())
    }
}

impl<'a> app::Module<'a> for NetStreams<'a> {
    type Vocab = BridgeNet;
    type View = &'a Wire<'a>;

    fn new(wire: &'a Wire<'a>) -> Self {
        Self {
            wire,
            streams: Vec::new(),
        }
    }
}

/// Serves the network over the transport: a stream by URL, a TCP connect
/// as a `tcp://` URL; the datagram, accept and wait requests refused. A
/// close leaves the read buffer to the pump; an open forgets it, the handle
/// being the origin's own ([`NetStreams::reopen`]).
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
            BridgeNetYield::Net(NetYield::Connect(NetConnectTo { endpoint, .. })) => match endpoint
            {
                NetEndpoint::Tcp { host, port } => {
                    let handle = self.reopen(&tcp_url(&host, port), false, answer.buffers());
                    answer.reply(<V as Yields<NetConnect>>::reply(Ok(handle)));
                }
                _ => {
                    let err = failed("The transport opens its streams by URL");
                    answer.fail::<NetConnect>(err);
                }
            },
            BridgeNetYield::Net(NetYield::Read(params)) => {
                let handle = params.handle;
                if params.timeout.is_some() {
                    let err = failed("The transport reads under its own deadline only");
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

/// The URL the transport opens a resolver's TCP stream by, an IPv6 host
/// between brackets.
fn tcp_url(host: &str, port: u16) -> String {
    match host.contains(':') && !host.starts_with('[') {
        true => format!("tcp://[{host}]:{port}"),
        false => format!("tcp://{host}:{port}"),
    }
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
    use std::{
        collections::VecDeque,
        panic::{AssertUnwindSafe, catch_unwind},
        time::Duration,
    };

    use io_free::{
        buffer::{Handle, ReadBuffers},
        io::Io,
        run::Run,
    };
    use io_net::{NetAsk, NetError, tls::NetTlsUpgradeParams};
    use io_random::RandomAsk;

    use crate::{
        app::AppVocab,
        client::{
            Client, Host,
            fake::hand,
            net::{NetUrlOpen, NetUrlOpenParams},
        },
        error::{BridgeError, host_failure},
    };

    const URL: &str = "imaps://example.org";

    const HTTPS: &str = "https://example.org/";

    /// A transport handing scripted chunks, keeping what it was written.
    #[derive(Default)]
    struct Chunks {
        reads: VecDeque<Result<Vec<u8>, BridgeError>>,
        written: Vec<u8>,
        upgrades: usize,
    }

    impl Host for Chunks {
        fn read(&mut self, _: &str, into: &mut [u8]) -> Result<usize, BridgeError> {
            if let Some(Err(_)) = self.reads.front() {
                return Err(self.reads.pop_front().unwrap().unwrap_err());
            }
            let Some(Ok(chunk)) = self.reads.front_mut() else {
                return Ok(0);
            };
            let n = hand(chunk, into);
            if chunk.is_empty() {
                self.reads.pop_front();
            }
            Ok(n)
        }

        fn write(&mut self, _: &str, bytes: &[u8]) -> Result<(), BridgeError> {
            self.written.extend_from_slice(bytes);
            Ok(())
        }

        fn begin(&mut self, _: &str) -> bool {
            false
        }

        fn settle(&mut self, _: &str) {}

        fn reset(&mut self, _: &str) {}

        fn starttls(&mut self, _: &str) -> Result<(), BridgeError> {
            self.upgrades += 1;
            Ok(())
        }

        fn serve(&mut self, _: &str) -> Result<String, BridgeError> {
            Err("no store".into())
        }
    }

    /// Reads the stream on [`URL`] until `len` octets came, through a
    /// buffer of `size`.
    fn read_all(client: &mut Client<Chunks>, size: usize, len: usize) -> Result<Vec<u8>, NetError> {
        client.app(|app| {
            app.buffers = ReadBuffers::new(size, 1024);
            let handle = app.modules.net.open(URL, false);

            app.run(|io| {
                io.read_until(handle, |mut view| {
                    let data = view.data();
                    (data.len() >= len).then(|| {
                        let data = data[..len].to_vec();
                        view.consume(len);
                        data
                    })
                })
            })
        })
    }

    /// A read asking a deadline of its own, a zero one included, fails at
    /// once and the transport is not read.
    #[test]
    fn a_read_asking_a_timeout_is_refused_unread() {
        let mut host = Chunks::default();
        host.reads.push_back(Ok(b"abc".to_vec()));
        let mut client = Client::new(host);

        let err = client.app(|app| {
            let handle = app.modules.net.open(URL, false);
            app.run(|io| io.read_timeout(handle, Duration::ZERO, |_| ()))
                .unwrap_err()
        });

        assert!(host_failure(&err).is_some(), "{err:?}");
        assert_eq!(client.host.reads.len(), 1, "the transport was not read");
    }

    /// A TLS upgrade asking an application protocol fails, nothing upgraded.
    #[test]
    fn an_upgrade_asking_alpn_is_refused() {
        let mut client = Client::new(Chunks::default());

        let err = client.app(|app| {
            let handle = app.modules.net.open(URL, false);
            let params = NetTlsUpgradeParams {
                handle,
                host: "example.org".into(),
                alpn: vec![String::from("http/1.1")],
            };
            app.run(|io| io.tls_upgrade(params.handle, params.host, params.alpn))
                .unwrap_err()
        });

        assert!(host_failure(&err).is_some(), "{err:?}");
        assert_eq!(client.host.upgrades, 0);
    }

    #[test]
    fn a_chunk_past_the_free_space_is_read_whole() {
        let mut host = Chunks::default();
        host.reads.push_back(Ok(b"0123456789abcdef".to_vec()));
        let mut client = Client::new(host);

        let read = read_all(&mut client, 4, 16).unwrap();

        assert_eq!(read, b"0123456789abcdef");
        assert!(client.host.reads.is_empty());
    }

    #[test]
    fn an_empty_chunk_ends_the_stream() {
        let mut host = Chunks::default();
        host.reads.push_back(Ok(b"abc".to_vec()));
        let mut client = Client::new(host);

        let err = read_all(&mut client, 16, 8).unwrap_err();

        assert!(matches!(err, NetError::Eof), "{err:?}");
    }

    #[test]
    fn a_transport_failure_reaches_the_coroutine_whole() {
        let mut host = Chunks::default();
        host.reads.push_back(Err(BridgeError {
            message: "Connection reset".into(),
            status: Some(503),
            ..Default::default()
        }));
        let mut client = Client::new(host);

        let err = read_all(&mut client, 16, 8).unwrap_err();
        let failed = host_failure(&err).expect("the transport's error as the source");

        assert_eq!(failed.message, "Connection reset");
        assert_eq!(failed.status, Some(503));
    }

    /// A transport keeping one connection, each request written queuing its
    /// reply line: a reset drops the connection with what it still holds.
    #[derive(Default)]
    struct Pooled {
        pending: Vec<u8>,
        resets: usize,
    }

    impl Host for Pooled {
        fn read(&mut self, _: &str, into: &mut [u8]) -> Result<usize, BridgeError> {
            Ok(hand(&mut self.pending, into))
        }

        fn write(&mut self, _: &str, bytes: &[u8]) -> Result<(), BridgeError> {
            self.pending.extend_from_slice(b"reply to ");
            self.pending.extend_from_slice(bytes);
            self.pending.push(b'\n');
            Ok(())
        }

        fn begin(&mut self, _: &str) -> bool {
            false
        }

        fn settle(&mut self, _: &str) {}

        fn reset(&mut self, _: &str) {
            self.pending.clear();
            self.resets += 1;
        }

        fn starttls(&mut self, _: &str) -> Result<(), BridgeError> {
            Ok(())
        }

        fn serve(&mut self, _: &str) -> Result<String, BridgeError> {
            Err("no store".into())
        }
    }

    /// Opens the stream on `url` as a coroutine does.
    async fn url_open(io: Io<AppVocab>, url: &str, throttled: bool) -> Handle {
        let params = NetUrlOpenParams {
            url: url.into(),
            throttled,
        };
        let opened = io.r#yield::<NetUrlOpen, _, _>(params, |opened| opened);
        opened.await.expect("the stream opened")
    }

    /// Reads the next line of `handle`'s stream, without its newline.
    async fn line(io: Io<AppVocab>, handle: Handle) -> Result<Vec<u8>, NetError> {
        io.read_until(handle, |mut view| {
            let at = view.data().iter().position(|byte| *byte == b'\n')?;
            let line = view.data()[..at].to_vec();
            view.consume(at + 1);
            Some(line)
        })
        .await
    }

    /// A run stopped before its reply leaves the stream out of step and
    /// the transport's connection holding the late reply: opening the
    /// origin again drops that connection, so the next request never
    /// reads the reply as its own.
    #[test]
    fn a_stream_left_out_of_step_is_reset_before_it_opens_again() {
        let mut client = Client::new(Pooled::default());

        let read = client.app(|app| {
            let stopped = catch_unwind(AssertUnwindSafe(|| {
                app.run(|io| async move {
                    let handle = url_open(io, URL, false).await;
                    io.write(handle, &[b"first"]).await.unwrap();
                    panic!("the run stops before its reply");
                })
            }));
            assert!(stopped.is_err());

            app.run(|io| async move {
                let handle = url_open(io, URL, false).await;
                io.write(handle, &[b"second"]).await?;
                line(io, handle).await
            })
        });

        assert_eq!(read.unwrap(), b"reply to second");
        assert_eq!(client.host.resets, 1);
    }

    /// A stream opened again in step keeps the transport's connection.
    #[test]
    fn a_stream_in_step_opens_again_on_its_connection() {
        let mut client = Client::new(Pooled::default());

        let read = client.app(|app| {
            app.run(|io| async move {
                let handle = url_open(io, URL, false).await;
                io.write(handle, &[b"first"]).await?;
                line(io, handle).await?;
                let handle = url_open(io, URL, false).await;
                io.write(handle, &[b"second"]).await?;
                line(io, handle).await
            })
        });

        assert_eq!(read.unwrap(), b"reply to second");
        assert_eq!(client.host.resets, 0);
    }

    /// An HTTP answer the throttling reads whole, its body past the read
    /// buffer's limit, reaches a coroutine consuming it as it comes.
    #[test]
    fn a_whole_answer_past_the_read_limit_is_read_through() {
        let body = vec![b'x'; 200 * 1024];
        let mut answer = format!(
            "HTTP/1.1 403 Forbidden\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .into_bytes();
        answer.extend_from_slice(&body);
        let len = answer.len();

        let mut host = Chunks::default();
        host.reads.push_back(Ok(answer));
        let mut client = Client::new(host);

        let read = client.app(|app| {
            app.buffers = ReadBuffers::new(16 * 1024, 64 * 1024);
            app.run(|io| async move {
                let handle = url_open(io, HTTPS, true).await;
                io.write(handle, &[b"GET / HTTP/1.1\r\n\r\n"]).await?;
                let mut total = 0;
                io.read_until(handle, |mut view| {
                    let n = view.data().len();
                    view.consume(n);
                    total += n;
                    (total >= len).then_some(total)
                })
                .await
            })
        });

        assert_eq!(read.unwrap(), len);
        assert!(client.host.reads.is_empty());
    }

    /// The bytes of a whole answer a stream did not read yet are dropped
    /// when its origin opens again: the next request reads its own answer.
    #[test]
    fn a_stream_opened_again_drops_what_it_carried() {
        let first = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789";
        let second = b"HTTP/1.1 204 No Content\r\n\r\n";

        let mut host = Chunks::default();
        host.reads.push_back(Ok(first.to_vec()));
        host.reads.push_back(Ok(second.to_vec()));
        let mut client = Client::new(host);

        let read = client.app(|app| {
            app.buffers = ReadBuffers::new(4, 1024);
            app.run(|io| async move {
                let handle = url_open(io, HTTPS, true).await;
                io.write(handle, &[b"GET /1 HTTP/1.1\r\n\r\n"]).await?;
                io.read(handle, |mut view| view.consume(4)).await?;
                let handle = url_open(io, HTTPS, true).await;
                io.write(handle, &[b"GET /2 HTTP/1.1\r\n\r\n"]).await?;
                io.read_until(handle, |mut view| {
                    let data = view.data();
                    (data.len() >= second.len()).then(|| {
                        let data = data[..second.len()].to_vec();
                        view.consume(second.len());
                        data
                    })
                })
                .await
            })
        });

        assert_eq!(read.unwrap(), second);
    }

    /// The catalogue answers the random bytes a SCRAM client nonce asks,
    /// without the transport.
    #[test]
    fn the_catalogue_draws_random_bytes() {
        let mut client = Client::new(Chunks::default());

        let bytes = client.app(|app| app.run(|io| io.random_bytes(32)));
        let bytes = bytes.expect("the bytes drawn");

        assert_eq!(bytes.len(), 32);
        assert!(bytes.iter().any(|byte| *byte != 0));
        assert!(client.host.written.is_empty());
    }
}
