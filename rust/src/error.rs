//! # Errors
//!
//! The bridge's failure type, [`BridgeError`], and how failures are
//! classified: the HTTP status of a coroutine failure, and which failed
//! writes have converged or been refused for good.

use core::{error::Error as StdError, fmt};

use io_gcal::v3::send::GcalSendError;
use io_gmail::v1::send::GmailSendError;
use io_gpeople::v1::{rest::people::vcard::GpeoplePersonVcardError, send::GpeopleSendError};
use io_gtasks::v1::send::GtasksSendError;
use io_jmap::rfc8620::{
    blob_download::JmapBlobDownloadError, blob_upload::JmapBlobUploadError, send::JmapSendError,
    session_get::JmapSessionGetError,
};
use io_msgraph::v1::{
    rest::users::contacts::vcard::MsgraphContactVcardError, send::MsgraphSendError,
};
use io_webdav::{
    rfc4918::{follow_redirects::WebdavFollowRedirectsError, send::WebdavSendError},
    rfc6578::sync_collection::WebdavSyncCollectionError,
};
use serde::Serialize;

/// One failed bridge operation, the `{"error", "status"?}` reply Java parses.
///
/// Java branches on the status (412 retries unguarded, 404 converges a
/// removal, 401 refreshes the token), so it is a field, not message prose.
#[derive(Clone, Debug, Default, Serialize)]
pub struct BridgeError {
    /// Human-readable failure message.
    #[serde(rename = "error")]
    pub message: String,
    /// Status of the failed HTTP round, absent on non-HTTP failures.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u16>,
    /// Whether the server refused the change as it stands (pimdir SYNC
    /// §4), which no later attempt makes it take: a sync answers its push
    /// `Refused`, which the engine holds, where any other failure is pushed
    /// again. Read off the server's answer ([`refuses`]), or set by the
    /// bridge on a write it refuses for good ([`BridgeError::refusal`]).
    #[serde(skip_serializing_if = "core::ops::Not::not")]
    pub refused: bool,
}

impl BridgeError {
    /// A write refused for good as it stands, by the server or by the
    /// bridge for an object no write of the backend can carry: [`REFUSED`],
    /// which a sync answers `Refused` (pimdir SYNC §4).
    pub fn refusal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            status: Some(REFUSED),
            refused: true,
        }
    }
}

impl fmt::Display for BridgeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.message.fmt(f)
    }
}

/// A failure of the app's transport, carried to a coroutine as the source
/// of a failed network request.
impl StdError for BridgeError {}

impl From<String> for BridgeError {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Default::default()
        }
    }
}

impl From<&str> for BridgeError {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

impl From<GpeoplePersonVcardError> for BridgeError {
    fn from(err: GpeoplePersonVcardError) -> Self {
        err.to_string().into()
    }
}

impl From<MsgraphContactVcardError> for BridgeError {
    fn from(err: MsgraphContactVcardError) -> Self {
        err.to_string().into()
    }
}

/// A failure and its sources, one level per message, joined by `: `.
pub fn chain(err: &(dyn StdError + 'static)) -> String {
    let mut message = err.to_string();
    let mut cause = err.source();
    while let Some(err) = cause {
        message.push_str(": ");
        message.push_str(&err.to_string());
        cause = err.source();
    }
    message
}

/// The failure of the app's transport a coroutine failed on, found in its
/// source chain: a failed network request carries it whole.
pub fn host_failure<'a>(err: &'a (dyn StdError + 'static)) -> Option<&'a BridgeError> {
    let mut cause = Some(err);
    while let Some(err) = cause {
        if let Some(host) = err.downcast_ref::<BridgeError>() {
            return Some(host);
        }
        cause = err.source();
    }
    None
}

/// A completed coroutine failure as the bridge error, with its HTTP status,
/// its message the failure's [`chain`].
pub fn coroutine_error(err: &(impl StdError + 'static)) -> BridgeError {
    BridgeError {
        message: chain(err),
        status: http_status(err),
        refused: refuses(err),
    }
}

/// Whether a server refused a request as it stands (pimdir SYNC §4), read
/// from the failure's source chain: Graph, a Google API, JMAP or a DAV
/// server answering a status naming the request ([`names_the_request`])
/// that names no quota nor rate limit, the account's state rather than the
/// change's, which the same change outlives; a duplicate `UID` is that
/// create's conflict, not a refusal. Any other failure cannot tell.
pub fn refuses(err: &(dyn StdError + 'static)) -> bool {
    let mut cause = Some(err);

    while let Some(err) = cause {
        if let Some(send) = err.downcast_ref::<MsgraphSendError>() {
            return send
                .api()
                .is_some_and(|api| graph_refuses(api.status, &api.code, &api.message));
        }
        if let Some(GmailSendError::Api(api)) = err.downcast_ref::<GmailSendError>() {
            return google_refuses(api.status, &api.message, &api.reasons, &api.detail_reasons)
                && api.google_status.as_deref() != Some("RESOURCE_EXHAUSTED");
        }
        if let Some(GcalSendError::Api(api)) = err.downcast_ref::<GcalSendError>() {
            return google_refuses(api.status, &api.message, &api.reasons, &api.detail_reasons)
                && api.google_status.as_deref() != Some("RESOURCE_EXHAUSTED");
        }
        if let Some(GpeopleSendError::Api(api)) = err.downcast_ref::<GpeopleSendError>() {
            return google_refuses(api.status, &api.message, &api.reasons, &api.detail_reasons)
                && api.google_status.as_deref() != Some("RESOURCE_EXHAUSTED");
        }
        if let Some(GtasksSendError::Api(api)) = err.downcast_ref::<GtasksSendError>() {
            return google_refuses(api.status, &api.message, &api.reasons, &api.detail_reasons)
                && api.google_status.as_deref() != Some("RESOURCE_EXHAUSTED");
        }
        if let Some(send) = err.downcast_ref::<WebdavSendError>() {
            return match send {
                WebdavSendError::HttpStatus { status, body } => dav_refuses(*status, body),
                _ => false,
            };
        }
        if let Some(WebdavFollowRedirectsError::HttpStatus { status, body }) =
            err.downcast_ref::<WebdavFollowRedirectsError>()
        {
            return dav_refuses(*status, body);
        }
        if let Some(JmapSendError::HttpStatus(status) | JmapSendError::Request { status, .. }) =
            err.downcast_ref()
        {
            return names_the_request(*status) && !throttled(&chain(err));
        }
        cause = err.source();
    }

    false
}

/// Whether an HTTP status names the request itself (pimdir SYNC §4): any
/// from 400 to 499 but those naming the credentials (401, 407), a state
/// that passes (408, 423, 425, 429) or a stale base (409, 412), as
/// neverest reads it.
pub fn names_the_request(status: u16) -> bool {
    (400..500).contains(&status) && !matches!(status, 401 | 407 | 408 | 409 | 412 | 423 | 425 | 429)
}

/// Whether Graph refused a request as it stands, alone or inside a
/// `$batch`: a status naming it, no quota (`ErrorQuotaExceeded`) nor rate
/// limit.
pub fn graph_refuses(status: u16, code: &str, message: &str) -> bool {
    names_the_request(status) && code != "ErrorQuotaExceeded" && !throttled(message)
}

/// Whether a Google API (Gmail, Calendar, People, Tasks) refused a request
/// as it stands: a status naming it, no reason nor text naming a quota or
/// a rate limit.
fn google_refuses(status: u16, message: &str, reasons: &[String], details: &[String]) -> bool {
    let limited = reasons.iter().chain(details).any(|reason| {
        let reason = reason.to_ascii_lowercase();
        reason.contains("limitexceeded") || reason.contains("quota")
    });
    names_the_request(status) && !limited && !throttled(message)
}

/// Whether a DAV server refused a request as it stands: a status naming
/// it, whose body names no exceeded quota (RFC 4331 section 6).
fn dav_refuses(status: u16, body: &str) -> bool {
    names_the_request(status) && !body.contains("quota-not-exceeded") && !throttled(body)
}

/// Whether a server's text names a quota or a rate limit, without case.
fn throttled(text: &str) -> bool {
    let text = text.to_ascii_lowercase();
    ["rate limit", "ratelimit", "quota", "usage limit"]
        .iter()
        .any(|limit| text.contains(limit))
}

/// The HTTP status of the failed round, from the failure's source chain.
///
/// Some coroutines fail with their own status variant sourcing nothing,
/// read by name: JMAP's session get (its 401 must refresh the token),
/// blob upload (a 413 is too large for good) and blob download. A write
/// io-webdav reads as a duplicate `UID` keeps the status it came in:
/// Fastmail's 403 to a second resource of one `UID` is that item's
/// refusal, not the pass's.
///
/// A `sync-collection` failure wraps its send transparently, which hides
/// it from the source chain: its status is read inside it.
fn http_status(err: &(dyn StdError + 'static)) -> Option<u16> {
    let mut cause = Some(err);

    while let Some(err) = cause {
        if let Some(
            WebdavSendError::HttpStatus { status, .. }
            | WebdavSendError::DuplicateUid { status, .. },
        ) = err.downcast_ref()
        {
            return Some(*status);
        }
        if let Some(WebdavFollowRedirectsError::HttpStatus { status, .. }) = err.downcast_ref() {
            return Some(*status);
        }
        if let Some(WebdavSyncCollectionError::Send(send)) = err.downcast_ref() {
            return http_status(send);
        }
        if let Some(JmapSendError::HttpStatus(status) | JmapSendError::Request { status, .. }) =
            err.downcast_ref()
        {
            return Some(*status);
        }
        if let Some(JmapSessionGetError::HttpStatus(status)) = err.downcast_ref() {
            return Some(*status);
        }
        if let Some(JmapBlobUploadError::HttpStatus(status)) = err.downcast_ref() {
            return Some(*status);
        }
        if let Some(JmapBlobDownloadError::HttpStatus(status)) = err.downcast_ref() {
            return Some(*status);
        }
        if let Some(send) = err.downcast_ref::<MsgraphSendError>() {
            return send.status();
        }
        if let Some(send) = err.downcast_ref::<GpeopleSendError>() {
            return send.status();
        }
        if let Some(send) = err.downcast_ref::<GcalSendError>() {
            return send.status();
        }
        if let Some(send) = err.downcast_ref::<GtasksSendError>() {
            return send.status();
        }
        if let Some(send) = err.downcast_ref::<GmailSendError>() {
            return send.status();
        }
        cause = err.source();
    }

    None
}

/// A write on a message the server no longer holds (404) as converged.
///
/// Deleted, purged, or a draft saved under a new id: a removal, a move or
/// a marker has nothing left to apply to, so it answers [`None`].
pub fn converged<T>(result: Result<T, BridgeError>) -> Result<Option<T>, BridgeError> {
    match result {
        Ok(done) => Ok(Some(done)),
        Err(err) if err.status == Some(404) => Ok(None),
        Err(err) => Err(err),
    }
}

/// The status of a write the server refused for good (422, unprocessable).
pub const REFUSED: u16 = 422;

/// Whether a failed write is one the server will refuse every time.
///
/// A 4xx naming the request itself, not a precondition (409, 412), a
/// throttle (429, a rate or quota 403), the token (401) or a gone event
/// (404, 410), which a later pass may well see through.
pub fn refused_for_good(err: &BridgeError) -> bool {
    match err.status {
        Some(403) => !throttled(&err.message),
        Some(401 | 404 | 409 | 410 | 412 | 429) => false,
        Some(status) => (400..500).contains(&status),
        None => false,
    }
}

/// What a write of several parts answers for those that did not land.
///
/// A failure a later pass may see through keeps it waiting (412); only
/// refusals for good make it [`REFUSED`]; [`None`] when every part landed.
pub fn parts_failure(failures: Vec<BridgeError>) -> Option<BridgeError> {
    let refused = failures.iter().all(refused_for_good);
    let first = failures
        .iter()
        .find(|err| !refused_for_good(err))
        .or(failures.first())?;

    Some(match refused {
        true => BridgeError::refusal(first.message.clone()),
        false => BridgeError {
            message: first.message.clone(),
            status: Some(412),
            ..Default::default()
        },
    })
}

#[cfg(test)]
mod tests {
    use io_jmap::rfc8620::{
        blob_upload::JmapBlobUploadError, error::JmapRequestError, send::JmapSendError,
        session_get::JmapSessionGetError,
    };
    use io_webdav::{
        rfc4918::send::WebdavSendError, rfc6578::sync_collection::WebdavSyncCollectionError,
    };
    use serde_json::{Value, from_slice, to_string};

    use crate::error::{BridgeError, REFUSED, coroutine_error, parts_failure, refused_for_good};

    #[test]
    fn bridge_error_serializes_the_wire_shape() {
        let plain: BridgeError = "Invalid URL".into();
        assert_eq!(to_string(&plain).unwrap(), r#"{"error":"Invalid URL"}"#,);

        let http = BridgeError {
            message: "WebDAV server returned HTTP 412".into(),
            status: Some(412),
            ..Default::default()
        };
        assert_eq!(
            to_string(&http).unwrap(),
            r#"{"error":"WebDAV server returned HTTP 412","status":412}"#,
        );
    }

    #[test]
    fn only_a_request_refused_as_such_is_refused_for_good() {
        let failed = |status, message: &str| BridgeError {
            message: message.into(),
            status: Some(status),
            ..Default::default()
        };

        assert!(refused_for_good(&failed(
            400,
            "ErrorOccurrenceCrossingBoundary"
        )));
        assert!(refused_for_good(&failed(403, "ErrorAccessDenied")));
        assert!(refused_for_good(&failed(422, "Unprocessable")));
        assert!(!refused_for_good(&failed(403, "Rate Limit Exceeded")));
        assert!(!refused_for_good(&failed(
            403,
            "Calendar usage limits exceeded."
        )));
        for status in [401, 404, 409, 410, 412, 429, 500, 503] {
            assert!(!refused_for_good(&failed(status, "")), "{status}");
        }
        assert!(!refused_for_good(&BridgeError::from("No connection")));
    }

    /// A `sync-collection` round or its fallback listing failing on an HTTP
    /// status keeps it, though the coroutine error wraps the send
    /// transparently: a 401 there must still ask to sign in again.
    #[test]
    fn a_sync_collection_status_crosses() {
        for status in [401, 404] {
            let send = WebdavSendError::HttpStatus {
                status,
                body: String::new(),
            };
            let err = coroutine_error(&WebdavSyncCollectionError::Send(send));
            assert_eq!(err.status, Some(status));
        }
    }

    /// A create or update refused for a `UID` the collection already holds
    /// crosses with the status the server wrapped it in: Java tells that
    /// item's refusal from a failed pass by the status alone.
    #[test]
    fn a_duplicate_uid_refusal_crosses_with_its_status() {
        for status in [403, 409] {
            let send = WebdavSendError::DuplicateUid {
                status,
                body: String::new(),
            };
            let err = coroutine_error(&send);
            assert_eq!(err.status, Some(status));
            assert!(err.message.contains("same UID"), "{}", err.message);
        }
    }

    /// Java tells a move the server cannot do (Google answers 404, others
    /// 405 or 501), which it meets by an upload, from one refused for the
    /// member's ETag or its `UID`, which refuses the create: by the status.
    #[test]
    fn a_refused_move_crosses_with_its_status() {
        for status in [404, 405, 412, 501] {
            let send = WebdavSendError::HttpStatus {
                status,
                body: String::new(),
            };
            assert_eq!(coroutine_error(&send).status, Some(status));
        }
        let send = WebdavSendError::DuplicateUid {
            status: 409,
            body: String::new(),
        };
        assert_eq!(coroutine_error(&send).status, Some(409));
    }

    /// A coroutine failure crosses with its causes, one level each, as the
    /// libraries' messages held them before they stopped printing them.
    #[test]
    fn a_coroutine_failure_crosses_with_its_causes() {
        use io_msgraph::v1::send::MsgraphSendError;

        let cause = from_slice::<Value>(b"").unwrap_err();
        let failure = coroutine_error(&MsgraphSendError::ParseResponse(cause));

        assert_eq!(
            failure.message,
            "Microsoft Graph response parsing failed: EOF while parsing a value at line 1 column 0"
        );
    }

    /// A JMAP request refused for a rate limit or a quota waits, though its
    /// status names the request: the problem type is read in the causes,
    /// where io-jmap keeps it.
    #[test]
    fn a_jmap_rate_limit_is_never_refused_for_good() {
        for type_name in ["urn:ietf:params:jmap:error:rateLimit", "overQuota"] {
            let error = JmapRequestError::Other {
                type_name: type_name.into(),
                detail: None,
            };
            let failure = coroutine_error(&JmapSendError::Request { status: 403, error });
            assert!(!failure.refused, "{type_name}");
        }

        let error = JmapRequestError::Other {
            type_name: "urn:ietf:params:jmap:error:notRequest".into(),
            detail: None,
        };
        assert!(coroutine_error(&JmapSendError::Request { status: 400, error }).refused);
    }

    #[test]
    fn a_status_the_failure_carries_itself_still_crosses() {
        // NOTE: JmapSessionGetError sources nothing, and a JMAP round's
        // first call is a session get: its 401 must cross to refresh.
        let session = coroutine_error(&JmapSessionGetError::HttpStatus(401));
        assert_eq!(session.status, Some(401));
        assert!(session.message.contains("401"));

        // NOTE: a blob upload's 413 is a message the outbox parks.
        let upload = coroutine_error(&JmapBlobUploadError::HttpStatus(413));
        assert_eq!(upload.status, Some(413));

        assert_eq!(
            coroutine_error(&JmapSendError::HttpStatus(412)).status,
            Some(412)
        );

        // NOTE: a 401 answered as problem details must refresh as well.
        for status in [400, 401] {
            let error = JmapRequestError::Other {
                type_name: "urn:ietf:params:jmap:error:notRequest".into(),
                detail: None,
            };
            let refused = coroutine_error(&JmapSendError::Request { status, error });
            assert_eq!(refused.status, Some(status));
        }

        let insecure = "http://jmap.example.org/api/".into();
        let parsed = coroutine_error(&JmapSessionGetError::InsecureUrl(insecure));
        assert_eq!(parsed.status, None);
    }

    /// A status naming the request refuses a mail change as it stands, but
    /// those naming the credentials, a passing state or a stale base, and a
    /// quota or a rate limit whatever its status (pimdir SYNC §4).
    #[test]
    fn a_mail_refusal_is_told_by_its_status_and_never_by_a_quota() {
        use io_gmail::v1::send::{GmailApiError, GmailSendError};
        use io_msgraph::v1::send::{MsgraphApiError, MsgraphSendError};

        let graph = |status, code: &str| {
            let body = format!(r#"{{"error": {{"code": "{code}", "message": "m"}}}}"#);
            let api = MsgraphApiError::parse(status, [], body.as_bytes());
            coroutine_error(&MsgraphSendError::Api(Box::new(api))).refused
        };
        assert!(graph(400, "ErrorInvalidRequest"));
        assert!(graph(403, "ErrorAccessDenied"));
        assert!(!graph(403, "ErrorQuotaExceeded"));
        for status in [401, 407, 408, 409, 412, 423, 425, 429, 500, 503, 507] {
            assert!(!graph(status, "Other"), "{status}");
        }

        let gmail = |status, reason: &str| {
            let body = format!(
                r#"{{"error": {{"code": {status}, "message": "m",
                    "errors": [{{"reason": "{reason}", "message": "m"}}]}}}}"#
            );
            let api = GmailApiError::parse(status, body.as_bytes());
            coroutine_error(&GmailSendError::Api(Box::new(api))).refused
        };
        assert!(gmail(400, "invalidArgument"));
        assert!(gmail(403, "insufficientPermissions"));
        assert!(!gmail(403, "userRateLimitExceeded"));
        assert!(!gmail(403, "quotaExceeded"));
        assert!(!gmail(429, "rateLimitExceeded"));
        assert!(!gmail(500, "backendError"));

        assert!(coroutine_error(&JmapSendError::HttpStatus(400)).refused);
        assert!(!coroutine_error(&JmapSendError::HttpStatus(412)).refused);
        assert!(!coroutine_error(&JmapSessionGetError::HttpStatus(403)).refused);
    }

    /// A contact, calendar or task write is refused as it stands by a status
    /// naming the request, a quota, a rate limit and a duplicate `UID` aside;
    /// a write the bridge refuses for good ([`REFUSED`]) is refused too.
    #[test]
    fn a_pim_refusal_is_told_by_its_status_and_never_by_a_quota() {
        use io_gcal::v3::send::{GcalApiError, GcalSendError};
        use io_gpeople::v1::send::{GpeopleApiError, GpeopleSendError};
        use io_gtasks::v1::send::{GtasksApiError, GtasksSendError};
        use io_webdav::rfc4918::send::WebdavSendError;

        let dav = |status, body: &str| {
            let body = body.to_string();
            coroutine_error(&WebdavSendError::HttpStatus { status, body }).refused
        };
        assert!(dav(400, ""));
        assert!(dav(403, ""));
        assert!(dav(415, ""));
        assert!(!dav(403, "<d:error><d:quota-not-exceeded/></d:error>"));
        for status in [401, 407, 409, 412, 423, 429, 500, 507] {
            assert!(!dav(status, ""), "{status}");
        }
        let duplicate = WebdavSendError::DuplicateUid {
            status: 403,
            body: String::new(),
        };
        assert!(!coroutine_error(&duplicate).refused);

        let body = |status: u16, reason: &str| {
            format!(
                r#"{{"error": {{"code": {status}, "message": "m",
                    "errors": [{{"reason": "{reason}", "message": "m"}}]}}}}"#
            )
        };
        let gcal = |status, reason: &str| {
            let api = GcalApiError::parse(status, body(status, reason).as_bytes());
            coroutine_error(&GcalSendError::Api(Box::new(api))).refused
        };
        assert!(gcal(400, "invalid"));
        assert!(gcal(403, "forbiddenForNonOrganizer"));
        assert!(!gcal(403, "rateLimitExceeded"));
        assert!(!gcal(403, "quotaExceeded"));
        assert!(!gcal(412, "conditionNotMet"));
        let people = |status, reason: &str| {
            let api = GpeopleApiError::parse(status, body(status, reason).as_bytes());
            coroutine_error(&GpeopleSendError::Api(Box::new(api))).refused
        };
        assert!(people(400, "badRequest"));
        assert!(!people(429, "rateLimitExceeded"));
        let tasks = |status, reason: &str| {
            let api = GtasksApiError::parse(status, body(status, reason).as_bytes());
            coroutine_error(&GtasksSendError::Api(Box::new(api))).refused
        };
        assert!(tasks(400, "invalid"));
        assert!(!tasks(403, "userRateLimitExceeded"));

        let failed = |status, message: &str| BridgeError {
            message: message.into(),
            status: Some(status),
            ..Default::default()
        };
        let refused = parts_failure(vec![failed(400, "invalid")]).unwrap();
        assert_eq!((refused.status, refused.refused), (Some(REFUSED), true));
        let waiting = parts_failure(vec![failed(400, "invalid"), failed(503, "")]).unwrap();
        assert_eq!((waiting.status, waiting.refused), (Some(412), false));
    }
}
