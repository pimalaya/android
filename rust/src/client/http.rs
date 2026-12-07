//! # HTTP
//!
//! io-http's exchange requests answered over the app's transport: the
//! HTTP pump every HTTP backend runs its coroutines through.
//!
//! An exchange ([`HttpSend`]) runs io-http's HTTP/1.1 send over the
//! stream its connector names ([`HttpKey`]), each byte through
//! [`Client::http_write`] and [`Client::http_read`] when throttled, so the
//! pacing, the retries and the settle rules of [`throttle`] stay as they
//! are, or through [`Client::write`] and [`Client::read`] when not (the
//! onboarding exchanges, as before).
//!
//! A redirect a coroutine asks about ([`HttpRedirectDecide`]) is decided
//! by the bridge's rules ([`Redirects`]), whatever the coroutine proposes,
//! or as it proposes ([`HttpRedirectRule::Proposed`]). A redirect the
//! rules refuse fails the run with the refusal, as it did before the
//! coroutine could be told to stop.
//!
//! A run answers the coroutine's own failure inside, and the transport's
//! outside: a failure of the app's transport ([`host_failure`]) or a
//! refused redirect.
//!
//! [`throttle`]: crate::client::throttle
//! [`HttpSend`]: io_http::coroutine::HttpSend
//! [`HttpRedirectDecide`]: io_http::coroutine::HttpRedirectDecide

use core::{error::Error as StdError, future::Future, pin::Pin};
use std::pin::pin;

use io_free::{
    buffer::{ReadBuffer, ReadBufferNone},
    io::Io,
    net::{Handle, Net, NetError, NetRead, NetWrite, NetYield},
    pump::{Pump, PumpState},
    vocab::Yields,
};
use io_http::{
    coroutine::{
        Http, HttpOutput, HttpRedirectDecideParams, HttpRedirectDecision, HttpSendError,
        HttpSendParams, HttpStreamClose, HttpStreamOpen, HttpStreamRead, HttpYield,
    },
    rfc9110::{
        response::HttpResponse,
        send::{HttpSendOptions, HttpSendOutput},
    },
    rfc9112::send::http11_send,
};
use url::Url;

use crate::{
    client::{
        Client, Host,
        net::fill,
        trust::{CrossOrigin, Redirects},
    },
    error::{BridgeError, coroutine_error, host_failure},
};

/// The size a read buffer of an exchange starts at, in octets.
const READ_BUFFER_SIZE: usize = 16 * 1024;

/// The size a read buffer of an exchange may grow to, in octets: past
/// the largest chunk the transport hands, a throttled answer read whole.
const READ_BUFFER_LIMIT: usize = 1024 * 1024;

/// The stream an exchange goes on.
#[derive(Clone, Copy)]
pub enum HttpKey<'a> {
    /// One URL for every exchange of the run, as a fixed API base.
    Fixed(&'a str),
    /// The URL of each request.
    Request,
}

/// How a run decides the redirects its coroutine asks about.
#[derive(Clone, Copy)]
pub enum HttpRedirectRule {
    /// By [`Redirects`]: five hops, never off https, another origin
    /// refused or followed without the credential.
    Trust(CrossOrigin),
    /// As the coroutine proposes.
    Proposed,
}

/// How a run sends: on which stream, throttled or not, and how its
/// redirects are decided.
#[derive(Clone, Copy)]
pub struct HttpWay<'a> {
    /// The stream each exchange goes on.
    pub key: HttpKey<'a>,
    /// Whether the bytes pass the throttling of [`Client::http_write`].
    pub throttled: bool,
    /// How redirects are decided.
    pub redirect: HttpRedirectRule,
}

impl<'a> HttpWay<'a> {
    /// Throttled exchanges on `url`, a redirect from another origin
    /// refused.
    pub fn fixed(url: &'a str) -> Self {
        Self {
            key: HttpKey::Fixed(url),
            throttled: true,
            redirect: HttpRedirectRule::Trust(CrossOrigin::Refuse),
        }
    }

    /// Throttled exchanges on each request's URL, a redirect to another
    /// origin refused.
    pub fn request() -> Self {
        Self {
            key: HttpKey::Request,
            throttled: true,
            redirect: HttpRedirectRule::Trust(CrossOrigin::Refuse),
        }
    }
}

/// The redirects one run decided, and the one it refused.
#[derive(Default)]
pub struct HttpRedirectState {
    chain: Option<Redirects>,
    /// The refusal that failed the run.
    pub refused: Option<BridgeError>,
}

impl<H: Host> Client<H> {
    /// Runs an HTTP coroutine to completion, keeping its own failure
    /// apart from the transport's.
    pub fn http<T, E>(
        &mut self,
        way: HttpWay<'_>,
        coroutine: Pin<&mut dyn Future<Output = Result<T, E>>>,
    ) -> Result<Result<T, E>, BridgeError>
    where
        E: StdError + 'static,
    {
        let mut redirects = HttpRedirectState::default();
        let mut pump = Pump::<Http, _, _>::new(coroutine, ReadBufferNone::default());

        let output = loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => match request {
                    HttpYield::Send(params) => {
                        answer.reply(HttpOutput::Send(self.http_send(way, params)));
                    }
                    HttpYield::RedirectDecide(params) => {
                        let decision = self.http_decide(way.redirect, &mut redirects, &params);
                        answer.reply(HttpOutput::RedirectDecide(decision));
                    }
                    HttpYield::StreamOpen(_) => {
                        answer.fail::<HttpStreamOpen>(no_stream());
                    }
                    HttpYield::StreamRead(_) => {
                        answer.fail::<HttpStreamRead>(no_stream());
                    }
                    HttpYield::StreamClose(_) => {
                        answer.fail::<HttpStreamClose>(no_stream());
                    }
                },
                PumpState::Complete(output) => break output,
            }
        };

        settle(output, redirects)
    }

    /// Runs a coroutine on `target`'s stream to completion, its failure
    /// the bridge's error.
    pub fn run<T, E>(
        &mut self,
        target: &Url,
        coroutine: impl Future<Output = Result<T, E>>,
    ) -> Result<T, BridgeError>
    where
        E: StdError + 'static,
    {
        let coroutine = pin!(coroutine);
        self.http(HttpWay::fixed(target.as_str()), coroutine)?
            .map_err(|err| coroutine_error(&err))
    }

    /// Sends one request on the stream `way` names and receives its
    /// response, the body whole.
    ///
    /// A failure leaving the stream mid-answer drops its connection, so
    /// the next request opens another.
    pub fn http_send(
        &mut self,
        way: HttpWay<'_>,
        params: HttpSendParams,
    ) -> Result<HttpResponse, HttpSendError> {
        let url = params.request.url.clone();
        let key = match way.key {
            HttpKey::Fixed(url) => url.to_string(),
            HttpKey::Request => url.as_str().to_string(),
        };

        match url.scheme() {
            "http" | "https" => {}
            scheme => return Err(HttpSendError::UrlUnsupportedScheme(scheme.into())),
        }
        if url.host().is_none() {
            return Err(HttpSendError::UrlMissingHost);
        }

        let opts = HttpSendOptions {
            max_body_len: params.max_body_len,
            ..Default::default()
        };
        let io = Io::<Net>::new();
        let send = pin!(http11_send(io, Handle(0), &params.request, opts));
        let mut buffer = ReadBuffer::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
        let mut pump = Pump::<Net, _, _>::new(send, &mut buffer);

        let sent = loop {
            match pump.resume() {
                PumpState::Yielded { request, answer } => match (way.throttled, request) {
                    (true, NetYield::Read((handle, None))) => match self.http_read(&key) {
                        Ok(bytes) => fill(answer, handle, &bytes),
                        Err(err) => answer.fail::<NetRead>(NetError::failed(err)),
                    },
                    (true, NetYield::Write((_, bytes))) => {
                        let written = self.http_write(&key, &bytes).map_err(NetError::failed);
                        answer.reply(<Net as Yields<NetWrite>>::reply(written));
                    }
                    (_, request) => self.answer(&key, request, answer),
                },
                PumpState::Complete(sent) => break sent,
            }
        };

        match sent {
            Ok(HttpSendOutput { response, .. }) => Ok(response),
            Err(err) => {
                if host_failure(&err).is_none() {
                    self.reset(&key);
                }
                Err(err.into())
            }
        }
    }

    /// Decides one redirect by `rule`, keeping the run's chain in
    /// `state`.
    pub fn http_decide(
        &mut self,
        rule: HttpRedirectRule,
        state: &mut HttpRedirectState,
        params: &HttpRedirectDecideParams,
    ) -> HttpRedirectDecision {
        let cross_origin = match rule {
            HttpRedirectRule::Proposed => return params.proposed,
            HttpRedirectRule::Trust(cross_origin) => cross_origin,
        };
        if state.refused.is_some() {
            return HttpRedirectDecision::Stop;
        }

        let chain = state
            .chain
            .get_or_insert_with(|| Redirects::new(&params.from, cross_origin));

        match chain.follow(&params.from, &params.to) {
            Ok(()) if chain.credentialed() => HttpRedirectDecision::FollowWithAuth,
            Ok(()) => HttpRedirectDecision::FollowWithoutAuth,
            Err(err) => {
                state.refused = Some(err);
                HttpRedirectDecision::Stop
            }
        }
    }
}

/// The failure of a streaming request: no coroutine the bridge runs
/// streams a body.
fn no_stream() -> NetError {
    NetError::failed(BridgeError::from("The bridge streams no HTTP body"))
}

/// A run's output as the bridge answers it: a refused redirect, then a
/// failure of the transport, outside; the coroutine's own failure inside.
pub fn settle<T, E>(
    output: Result<T, E>,
    redirects: HttpRedirectState,
) -> Result<Result<T, E>, BridgeError>
where
    E: StdError + 'static,
{
    if let Some(refused) = redirects.refused {
        return Err(refused);
    }

    match output {
        Err(err) => match host_failure(&err) {
            Some(failure) => Err(failure.clone()),
            None => Ok(Err(err)),
        },
        ok => Ok(ok),
    }
}
