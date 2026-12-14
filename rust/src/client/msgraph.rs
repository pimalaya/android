//! # Microsoft Graph
//!
//! The [`Msgraph`] backend: the runners and the JSON batching that the
//! contact, calendar and mail Graph verbs share.

use core::future::Future;
use std::pin::pin;

use io_free::io::Io;
use io_http::coroutine::Http;
use io_msgraph::v1::{
    rest::batch::{
        MSGRAPH_BATCH_MAX_REQUESTS, MsgraphBatchRequest, MsgraphBatchResponse, msgraph_batch,
    },
    send::{MSGRAPH_API_BASE, MsgraphSendError, MsgraphSendOutput},
};
use secrecy::SecretString;
use url::Url;

use crate::{
    client::{Auth, Client, Host, http::HttpWay},
    error::{BridgeError, coroutine_error},
};

/// The vocabulary token of every Graph coroutine.
pub const IO: Io<Http> = Io::new();

/// A Microsoft account's Graph API, signed in to with an OAuth 2.0 token.
pub struct Msgraph<'c, H> {
    pub client: &'c mut Client<H>,
    pub token: &'c str,
}

/// Graph coroutine runners, every request on the Graph origin's stream.
impl<H: Host> Msgraph<'_, H> {
    /// Runs a Microsoft Graph coroutine to completion.
    pub fn run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<MsgraphSendOutput<T>, MsgraphSendError>>,
    ) -> Result<T, BridgeError> {
        self.try_run(coroutine)?
            .map_err(|err| coroutine_error(&err))
    }

    /// [`Self::run`] keeping Graph's own error inside the transport's.
    ///
    /// A caller can then tell its status apart (an expired delta link).
    pub fn try_run<T>(
        &mut self,
        coroutine: impl Future<Output = Result<MsgraphSendOutput<T>, MsgraphSendError>>,
    ) -> Result<Result<T, MsgraphSendError>, BridgeError> {
        let coroutine = pin!(coroutine);
        let output = self
            .client
            .http(HttpWay::fixed(MSGRAPH_API_BASE), coroutine)?;
        Ok(output.map(|output| output.response))
    }

    /// The `Authorization` value of the account's token.
    pub fn auth(&self) -> SecretString {
        Auth::bearer(self.token)
    }
}

/// Graph JSON batching, shared by the batched contact and event reads.
impl<H: Host> Msgraph<'_, H> {
    /// Sends one `$batch` of at most [`MSGRAPH_BATCH_MAX_REQUESTS`].
    pub fn batch(
        &mut self,
        requests: &[MsgraphBatchRequest],
    ) -> Result<Vec<MsgraphBatchResponse>, BridgeError> {
        let auth = self.auth();
        let coroutine = msgraph_batch(IO, &auth, requests);
        Ok(self.run(coroutine)?.responses)
    }
}

pub fn parse_graph_url(raw: &str) -> Result<Url, BridgeError> {
    Url::parse(raw).map_err(|err| format!("Invalid Graph page URL `{raw}`: {err}").into())
}

/// An address under the Graph API version.
pub fn graph_url(path: &str) -> Result<Url, BridgeError> {
    Url::parse(MSGRAPH_API_BASE)
        .and_then(|base| base.join(path))
        .map_err(|err| err.to_string().into())
}

/// An address as a batch names it, relative to the API version.
pub fn relative(url: &Url) -> String {
    let base = MSGRAPH_API_BASE.trim_end_matches('/');
    url.as_str()
        .strip_prefix(base)
        .unwrap_or(url.as_str())
        .to_owned()
}

/// Sends `urls` as GETs, 20 to a `$batch`, answering each reply in order.
///
/// A reply is its body, or [`None`] when the batch could not serve it, for
/// the caller to send again on its own.
pub fn batched<F>(
    mut send: F,
    urls: &[Url],
) -> Result<Vec<Option<MsgraphBatchResponse>>, BridgeError>
where
    F: FnMut(&[MsgraphBatchRequest]) -> Result<Vec<MsgraphBatchResponse>, BridgeError>,
{
    let mut replies: Vec<Option<MsgraphBatchResponse>> = Vec::with_capacity(urls.len());
    replies.resize_with(urls.len(), || None);

    for (chunk, urls) in urls.chunks(MSGRAPH_BATCH_MAX_REQUESTS).enumerate() {
        let requests: Vec<MsgraphBatchRequest> = urls
            .iter()
            .enumerate()
            .map(|(index, url)| MsgraphBatchRequest {
                id: index.to_string(),
                method: String::from("GET"),
                url: relative(url),
                ..Default::default()
            })
            .collect();
        for reply in send(&requests)? {
            let Some(index) = reply.id.parse::<usize>().ok().filter(|i| *i < urls.len()) else {
                continue;
            };
            replies[chunk * MSGRAPH_BATCH_MAX_REQUESTS + index] = Some(reply);
        }
    }

    Ok(replies)
}

/// A read sent on its own, a 404 (what Graph no longer holds) [`None`].
pub fn alone<T>(read: Result<T, BridgeError>) -> Result<Option<T>, BridgeError> {
    match read {
        Ok(value) => Ok(Some(value)),
        Err(err) if err.status == Some(404) => Ok(None),
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use io_msgraph::v1::rest::batch::MsgraphBatchResponse;
    use serde_json::json;
    use url::Url;

    use crate::{
        client::msgraph::{alone, batched, graph_url},
        error::BridgeError,
    };

    /// `count` URLs under the API, one per contact.
    fn urls(count: usize) -> Vec<Url> {
        (0..count)
            .map(|at| graph_url(&format!("me/contacts/c{at}")).unwrap())
            .collect()
    }

    /// A hundred and twenty GETs ride six batches of twenty, each request
    /// named by its URL relative to the API version.
    #[test]
    fn a_hundred_and_twenty_reads_ride_six_batches_of_twenty() {
        let mut sizes = Vec::new();
        let urls = urls(120);

        let replies = batched(
            |requests| {
                sizes.push(requests.len());
                assert!(requests.iter().all(|request| request.method == "GET"));
                assert!(requests[0].url.starts_with("/me/contacts/c"));
                Ok(Vec::new())
            },
            &urls,
        )
        .unwrap();

        assert_eq!(sizes, [20; 6]);
        assert_eq!(replies.len(), 120);
    }

    /// Replies coming out of order land on the URLs they answer; a reply
    /// the batch left out, or naming no request of its batch, is none.
    #[test]
    fn replies_out_of_order_land_on_their_urls() {
        let urls = urls(22);
        let mut batch = 0;

        let replies = batched(
            |requests| {
                batch += 1;
                let reply = |id: &str| MsgraphBatchResponse {
                    id: id.into(),
                    status: 200,
                    body: Some(json!({ "batch": batch, "id": id })),
                    ..Default::default()
                };
                assert_eq!(
                    requests[1].url,
                    format!("/me/contacts/c{}", 20 * (batch - 1) + 1)
                );
                Ok(match batch {
                    1 => vec![reply("3"), reply("0"), reply("99"), reply("x")],
                    _ => vec![reply("1")],
                })
            },
            &urls,
        )
        .unwrap();

        let answered: Vec<usize> = (0..urls.len())
            .filter(|at| replies[*at].is_some())
            .collect();
        assert_eq!(answered, [0, 3, 21]);
        let last = replies[21].as_ref().unwrap();
        assert_eq!(last.body, Some(json!({ "batch": 2, "id": "1" })));
    }

    /// A lone read answering 404 is what Graph no longer holds; any other
    /// failure fails the read with its status.
    #[test]
    fn a_lone_read_gone_is_none_and_any_other_failure_fails() {
        let gone = BridgeError {
            status: Some(404),
            ..BridgeError::from("Not found")
        };
        let busy = BridgeError {
            status: Some(503),
            ..BridgeError::from("Unavailable")
        };

        assert_eq!(alone(Ok::<_, BridgeError>(7)).unwrap(), Some(7));
        assert_eq!(alone::<u8>(Err(gone)).unwrap(), None);
        assert_eq!(alone::<u8>(Err(busy)).unwrap_err().status, Some(503));
    }
}
