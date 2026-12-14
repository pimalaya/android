//! # HTTP
//!
//! io-http's exchange requests answered over the app's transport: the
//! HTTP layer every HTTP backend runs its coroutines through.
//!
//! io-http gives [`HttpSend`] no slot of the catalogue, so a coroutine over
//! [`Http`] runs inside [`http_layer`], a coroutine of the bridge's own on
//! the [`App`]. An exchange ([`http_send`]) runs io-http's HTTP/1.1 send on
//! the stream its [`HttpKey`] names, opened by URL ([`NetUrlOpen`]): a
//! throttled one through [`Client::http_write`] and [`Client::http_read`],
//! so the pacing, the retries and the settle rules of [`throttle`] stay as
//! they are, the others (onboarding) as they are written and read.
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
//! [`App`]: crate::app::App

use core::{error::Error as StdError, future::Future, pin::Pin};
use std::pin::pin;

use io_free::{
    buffer::{ReadBufferNone, ReadBuffers},
    io::Io,
    pump::{Pump, PumpState},
    run::Run,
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
use io_net::{NetAsk, NetError};
use url::Url;

use crate::{
    app::AppVocab,
    client::{
        Client, Host,
        net::{NetUrlOpen, NetUrlOpenParams},
        trust::{CrossOrigin, Redirects},
    },
    error::{BridgeError, coroutine_error, host_failure},
};

/// The size a read buffer of an exchange starts at, in octets.
pub const READ_BUFFER_SIZE: usize = 16 * 1024;

/// The size a read buffer of an exchange may grow to, in octets: the most
/// a coroutine leaves unread, a throttled answer read whole spread over as
/// many reads as it needs.
pub const READ_BUFFER_LIMIT: usize = 1024 * 1024;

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

impl HttpRedirectState {
    /// Decides one redirect by `rule`, keeping the run's chain.
    pub fn decide(
        &mut self,
        rule: HttpRedirectRule,
        params: &HttpRedirectDecideParams,
    ) -> HttpRedirectDecision {
        let cross_origin = match rule {
            HttpRedirectRule::Proposed => return params.proposed,
            HttpRedirectRule::Trust(cross_origin) => cross_origin,
        };
        if self.refused.is_some() {
            return HttpRedirectDecision::Stop;
        }

        let chain = self
            .chain
            .get_or_insert_with(|| Redirects::new(&params.from, cross_origin));

        match chain.follow(&params.from, &params.to) {
            Ok(()) if chain.credentialed() => HttpRedirectDecision::FollowWithAuth,
            Ok(()) => HttpRedirectDecision::FollowWithoutAuth,
            Err(err) => {
                self.refused = Some(err);
                HttpRedirectDecision::Stop
            }
        }
    }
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

        let output = self.app(|app| {
            app.buffers = ReadBuffers::new(READ_BUFFER_SIZE, READ_BUFFER_LIMIT);
            app.run(|io| http_layer(io, coroutine, way, &mut redirects))
        });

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
}

/// Runs `inner`, a coroutine over [`Http`], on the catalogue: its
/// exchanges by [`http_send`] the way `way` says, its redirects decided
/// into `redirects`, a streamed body refused.
pub async fn http_layer<T>(
    io: Io<AppVocab>,
    inner: Pin<&mut (dyn Future<Output = T> + '_)>,
    way: HttpWay<'_>,
    redirects: &mut HttpRedirectState,
) -> T {
    let mut pump = Pump::<Http, _, _>::new(inner, ReadBufferNone::default());

    loop {
        let (request, answer) = match pump.resume() {
            PumpState::Yielded { request, answer } => (request, answer),
            PumpState::Complete(output) => break output,
        };

        match request {
            HttpYield::Send(params) => {
                let sent = http_send(io, way, params).await;
                answer.reply(HttpOutput::Send(sent));
            }
            HttpYield::RedirectDecide(params) => {
                let decision = redirects.decide(way.redirect, &params);
                answer.reply(HttpOutput::RedirectDecide(decision));
            }
            HttpYield::StreamOpen(_) => answer.fail::<HttpStreamOpen>(no_stream()),
            HttpYield::StreamRead(_) => answer.fail::<HttpStreamRead>(no_stream()),
            HttpYield::StreamClose(_) => answer.fail::<HttpStreamClose>(no_stream()),
        }
    }
}

/// Sends one request on the stream `way` names and receives its response,
/// the body whole.
///
/// A failure leaving the stream mid-answer closes its connection, so the
/// next request opens another.
pub async fn http_send(
    io: Io<AppVocab>,
    way: HttpWay<'_>,
    params: HttpSendParams,
) -> Result<HttpResponse, HttpSendError> {
    let url = &params.request.url;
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

    let open = NetUrlOpenParams {
        url: key,
        throttled: way.throttled,
    };
    let handle = io.r#yield::<NetUrlOpen, _, _>(open, |opened| opened);
    let handle = handle.await.map_err(HttpSendError::Connect)?;

    let opts = HttpSendOptions {
        max_body_len: params.max_body_len,
        ..Default::default()
    };
    let sent = http11_send(io, handle, &params.request, opts).await;

    match sent {
        Ok(HttpSendOutput { response, .. }) => Ok(response),
        Err(err) => {
            if host_failure(&err).is_none() {
                let _ = io.close(handle).await;
            }
            Err(err.into())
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

#[cfg(test)]
mod tests {
    use std::fmt;

    use io_http::{
        coroutine::{HttpRedirectDecideParams, HttpRedirectDecision},
        rfc9110::status::HttpStatusCode,
    };
    use url::Url;

    use crate::client::{
        http::{HttpRedirectRule, HttpRedirectState, settle},
        trust::CrossOrigin,
    };

    /// A redirect asked about from `from` to `to`, a GET the coroutine
    /// proposes to follow with its credential.
    fn hop(from: &str, to: &str) -> HttpRedirectDecideParams {
        let from: Url = from.parse().unwrap();
        let to: Url = to.parse().unwrap();
        HttpRedirectDecideParams {
            status: HttpStatusCode(302),
            method: "GET".into(),
            same_origin: from.origin() == to.origin(),
            from,
            to,
            proposed: HttpRedirectDecision::FollowWithAuth,
        }
    }

    /// A hop on the same server is followed with the credential.
    #[test]
    fn a_redirect_on_the_same_server_keeps_the_credential() {
        let mut redirects = HttpRedirectState::default();
        let rule = HttpRedirectRule::Trust(CrossOrigin::Refuse);

        let decision = redirects.decide(
            rule,
            &hop("https://dav.example.org/", "https://dav.example.org/dav/"),
        );

        assert_eq!(decision, HttpRedirectDecision::FollowWithAuth);
        assert!(redirects.refused.is_none());
    }

    /// A credentialed DAV request or JMAP session fetch is not followed to
    /// another server: the run stops, failing with the refusal.
    #[test]
    fn a_redirect_to_another_server_is_refused() {
        for (from, to) in [
            ("https://dav.example.org/", "https://evil.example/"),
            (
                "https://api.example.org/jmap/session",
                "https://evil.example/jmap/session",
            ),
        ] {
            let mut redirects = HttpRedirectState::default();
            let rule = HttpRedirectRule::Trust(CrossOrigin::Refuse);

            let decision = redirects.decide(rule, &hop(from, to));
            let again = redirects.decide(rule, &hop(from, from));
            let err = settle::<(), fmt::Error>(Ok(()), redirects).unwrap_err();

            assert_eq!(decision, HttpRedirectDecision::Stop);
            assert_eq!(
                again,
                HttpRedirectDecision::Stop,
                "a refused run stays stopped"
            );
            assert!(err.message.contains("another server"), "{}", err.message);
        }
    }

    /// A JMAP download answered from a CDN is followed without the token.
    #[test]
    fn a_blob_download_follows_a_cdn_without_the_token() {
        let mut redirects = HttpRedirectState::default();
        let rule = HttpRedirectRule::Trust(CrossOrigin::Anonymous);

        let decision = redirects.decide(
            rule,
            &hop(
                "https://api.example.org/download/a1/b1",
                "https://cdn.example.net/b1?sig=x",
            ),
        );

        assert_eq!(decision, HttpRedirectDecision::FollowWithoutAuth);
        assert!(redirects.refused.is_none());
    }

    /// A run deciding as its coroutine proposes takes the proposal whole.
    #[test]
    fn a_proposed_redirect_is_decided_as_proposed() {
        let mut redirects = HttpRedirectState::default();

        let decision = redirects.decide(
            HttpRedirectRule::Proposed,
            &hop("https://example.org/", "https://evil.example/"),
        );

        assert_eq!(decision, HttpRedirectDecision::FollowWithAuth);
    }
}
