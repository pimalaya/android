//! # Network answers
//!
//! io-free's network requests answered over the app's [`Host`]: a stream
//! is the transport's connection on a URL, which the pump names for each
//! handle, so the library opens no socket of its own.
//!
//! A read takes the chunk the transport hands, however large, spread over
//! as many fills of the read buffer as it needs; its deadline is the
//! transport's, so a read asking one of its own, a zero one included, is
//! refused rather than blocking past it. A TLS upgrade offers no
//! application protocol, so one asking any is refused. A failure of the
//! transport reaches the coroutine as a failed request whose source is the
//! [`BridgeError`] itself.

use io_free::{
    buffer::{HostBuffers, ReadBufferFull},
    net::{
        Handle, NetClose, NetConnect, NetError, NetIo, NetRead, NetTlsUpgrade, NetWrite, NetYield,
    },
    pump::Answer,
    vocab::Yields,
};
use url::Url;

use crate::{
    client::{Client, Host},
    error::BridgeError,
};

impl<H: Host> Client<H> {
    /// Answers one network request on the stream open on `url`.
    ///
    /// A connection is refused, the transport opening a stream on its
    /// URL's first use. A TLS upgrade verifies the URL's host and offers
    /// no ALPN, so one asking another name or a protocol is refused, and so
    /// is a read asking a timeout. A close drops the connection.
    pub fn answer<V: NetIo, B: HostBuffers>(
        &mut self,
        url: &str,
        ask: NetYield,
        mut answer: Answer<'_, V, B>,
    ) {
        match ask {
            NetYield::Connect(_) => {
                let err = BridgeError::from("The transport opens its streams by URL");
                answer.fail::<NetConnect>(NetError::failed(err));
            }
            NetYield::TlsUpgrade((_, name, alpn)) => match self.upgrade(url, &name, &alpn) {
                Ok(()) => answer.reply(<V as Yields<NetTlsUpgrade>>::reply(Ok(()))),
                Err(err) => answer.fail::<NetTlsUpgrade>(NetError::failed(err)),
            },
            NetYield::Read((_, Some(_))) => {
                let err = BridgeError::from("The transport reads under its own deadline only");
                answer.fail::<NetRead>(NetError::failed(err));
            }
            NetYield::Read((handle, None)) => match self.read(url) {
                Ok(bytes) => fill(answer, handle, &bytes),
                Err(err) => answer.fail::<NetRead>(NetError::failed(err)),
            },
            NetYield::Write((_, bytes)) => {
                let written = self.write(url, &bytes).map_err(NetError::failed);
                answer.reply(<V as Yields<NetWrite>>::reply(written));
            }
            NetYield::Close(handle) => {
                self.reset(url);
                answer.buffers().remove(handle);
                answer.reply(<V as Yields<NetClose>>::reply(Ok(())));
            }
        }
    }

    /// Upgrades `url`'s stream to TLS for `name`, which must be its host,
    /// offering no application protocol.
    fn upgrade(&mut self, url: &str, name: &str, alpn: &[String]) -> Result<(), BridgeError> {
        let host = Url::parse(url)
            .ok()
            .and_then(|url| url.host_str().map(String::from));
        if host.as_deref() != Some(name) {
            return Err(format!("TLS asked for `{name}`, the stream verifies {url}").into());
        }
        if !alpn.is_empty() {
            return Err("The transport offers no application protocol over TLS".into());
        }
        self.starttls(url)
    }
}

/// Answers `handle`'s read with `bytes`, an empty chunk being the end of
/// the stream.
pub fn fill<V: Yields<NetRead>, B: HostBuffers>(
    mut answer: Answer<'_, V, B>,
    handle: Handle,
    mut bytes: &[u8],
) {
    loop {
        let spare = match answer.spare(handle) {
            Ok(spare) => spare,
            Err(err) => return answer.fail::<NetRead>(err.into()),
        };
        let n = spare.len().min(bytes.len());
        spare[..n].copy_from_slice(&bytes[..n]);
        bytes = &bytes[n..];

        if bytes.is_empty() {
            return answer.filled(handle, n);
        }
        answer.buffers().filled(handle, n);
    }
}

/// Puts `bytes` read past a request's need back into `handle`'s buffer,
/// for the coroutine's next read.
pub fn put_back<B: HostBuffers>(
    buffers: &mut B,
    handle: Handle,
    mut bytes: &[u8],
) -> Result<(), ReadBufferFull> {
    while !bytes.is_empty() {
        let spare = buffers.spare(handle)?;
        let n = spare.len().min(bytes.len());
        spare[..n].copy_from_slice(&bytes[..n]);
        bytes = &bytes[n..];
        buffers.filled(handle, n);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{collections::VecDeque, pin::pin, time::Duration};

    use io_free::{
        buffer::ReadBuffer,
        io::Io,
        net::{Handle, Net, NetError},
        pump::{Pump, PumpState},
    };

    use crate::{
        client::{Client, Host},
        error::{BridgeError, host_failure},
    };

    const URL: &str = "imaps://example.org";

    /// A transport handing scripted chunks, keeping what it was written.
    #[derive(Default)]
    struct Chunks {
        reads: VecDeque<Result<Vec<u8>, BridgeError>>,
        written: Vec<u8>,
        upgrades: usize,
    }

    impl Host for Chunks {
        fn read(&mut self, _: &str) -> Result<Vec<u8>, BridgeError> {
            self.reads.pop_front().unwrap_or(Ok(Vec::new()))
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

    /// Reads `handle` until `len` octets came, through a buffer of `size`.
    fn read_all(client: &mut Client<Chunks>, size: usize, len: usize) -> Result<Vec<u8>, NetError> {
        let io = Io::<Net>::new();
        let read = io.read_until(Handle(0), |mut view| {
            let data = view.data();
            (data.len() >= len).then(|| {
                let data = data[..len].to_vec();
                view.consume(len);
                data
            })
        });
        let mut buffer = ReadBuffer::new(size, 1024);
        let read = pin!(read);
        let mut pump = Pump::<Net, _, _>::new(read, &mut buffer);

        loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => client.answer(URL, request, answer),
                PumpState::Complete(output) => return output,
            }
        }
    }

    /// A read asking a deadline of its own, a zero one included, fails at
    /// once and the transport is not read.
    #[test]
    fn a_read_asking_a_timeout_is_refused_unread() {
        let mut host = Chunks::default();
        host.reads.push_back(Ok(b"abc".to_vec()));
        let mut client = Client::new(host);

        let io = Io::<Net>::new();
        let read = pin!(io.read_timeout(Handle(0), Duration::ZERO, |_| ()));
        let mut buffer = ReadBuffer::new(16, 64);
        let mut pump = Pump::<Net, _, _>::new(read, &mut buffer);
        let err = loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => client.answer(URL, request, answer),
                PumpState::Complete(output) => break output.unwrap_err(),
            }
        };

        assert!(host_failure(&err).is_some(), "{err:?}");
        assert_eq!(client.host.reads.len(), 1, "the transport was not read");
    }

    /// A TLS upgrade asking an application protocol fails, nothing upgraded.
    #[test]
    fn an_upgrade_asking_alpn_is_refused() {
        let mut client = Client::new(Chunks::default());

        let io = Io::<Net>::new();
        let alpn = vec![String::from("http/1.1")];
        let upgrade = pin!(io.tls_upgrade(Handle(0), "example.org".into(), alpn));
        let mut pump = Pump::<Net, _, _>::new(upgrade, ReadBuffer::new(16, 64));
        let err = loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => client.answer(URL, request, answer),
                PumpState::Complete(output) => break output.unwrap_err(),
            }
        };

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
}
