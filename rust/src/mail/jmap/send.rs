//! # JMAP send
//!
//! One stored message sent over a JMAP session (RFC 8621 section 7):
//! imported into Drafts without `Bcc`, submitted as [`identity_for`] to
//! the envelope its intent states, the blind recipients among them, then
//! filed in Sent.
//!
//! An app-owned coroutine: the order of its calls and what each answer
//! decides are the app's, each call one run of the session
//! ([`JmapSendCall`]).
//!
//! [`identity_for`]: crate::mail::jmap::identity_for

use core::convert::identity;

use io_free::{io::Io, vocab::Request};
use io_jmap::rfc8621::{
    email::import::JmapEmailImportOutput,
    email_submission::set::{JmapEmailSubmissionSetArgs, JmapEmailSubmissionSetOutput},
    identity::JmapIdentity,
};
use log::warn;

use crate::{
    error::BridgeError,
    mail::{
        SendFailure,
        compose::Composed,
        jmap::{import_refusal, send_plan, sender_identity, submission_args, submission_outcome},
    },
};

/// The calls a send asks of its session, each answered by one run.
pub struct JmapSendCall;

impl Request for JmapSendCall {
    type Params = JmapSendAsk;
    type Output<'a> = JmapSendReply;
}

/// One call a send asks.
#[derive(Debug)]
pub enum JmapSendAsk {
    /// `Identity/get`: the identities the account may send as.
    Identities,
    /// `Mailbox/get`: the account's mailboxes as `(id, path, role)`.
    Mailboxes,
    /// The message's upload (RFC 8620 section 6.1), answering its blob id.
    Upload(Vec<u8>),
    /// `Email/import` of the blob into the mailbox `drafts`, as a draft,
    /// seen.
    Import { blob: String, drafts: String },
    /// `EmailSubmission/set`.
    Submit(Box<JmapEmailSubmissionSetArgs>),
    /// `Email/set` destroying one draft, one gone already destroyed.
    Destroy(String),
}

/// The answer of one [`JmapSendAsk`], of the same name.
pub enum JmapSendReply {
    Identities(Result<Vec<JmapIdentity>, BridgeError>),
    Mailboxes(Result<Vec<(String, String, String)>, BridgeError>),
    Upload(Result<String, BridgeError>),
    Import(Result<JmapEmailImportOutput, BridgeError>),
    Submit(Result<JmapEmailSubmissionSetOutput, SendFailure>),
    Destroy(Result<(), BridgeError>),
}

/// Sends `composed`, the server taking `max_upload` bytes at most.
///
/// What no later pass changes is refused for good before anything is
/// written ([`send_plan`]). Only the submission's own call may have sent it
/// ([`SendFailure::taken`]): a submission never answered keeps its draft,
/// one refused destroys it.
pub async fn jmap_send(
    io: Io<JmapSendCall>,
    composed: &Composed,
    max_upload: Option<u64>,
) -> Result<(), SendFailure> {
    let Composed {
        message,
        sender,
        recipients,
    } = composed;

    let JmapSendReply::Identities(identities) = call(io, JmapSendAsk::Identities).await else {
        return Err(out_of_step());
    };
    let identity = sender_identity(&identities?, sender)?;

    let JmapSendReply::Mailboxes(mailboxes) = call(io, JmapSendAsk::Mailboxes).await else {
        return Err(out_of_step());
    };
    let plan = send_plan(identity, &mailboxes?, message.len(), max_upload)?;

    let JmapSendReply::Upload(blob) = call(io, JmapSendAsk::Upload(message.clone())).await else {
        return Err(out_of_step());
    };
    let import = JmapSendAsk::Import {
        blob: blob?,
        drafts: plan.drafts.clone(),
    };
    let JmapSendReply::Import(imported) = call(io, import).await else {
        return Err(out_of_step());
    };
    let imported = imported?;
    if let Some(err) = imported.not_created.into_values().next() {
        return Err(SendFailure::unsent(import_refusal(err)));
    }
    let email = imported
        .created
        .into_values()
        .next()
        .and_then(|email| email.id)
        .ok_or_else(|| SendFailure::unsent("The server imported the message under no id"))?;

    let args = submission_args(&plan, &email, sender, recipients);
    let JmapSendReply::Submit(out) = call(io, JmapSendAsk::Submit(Box::new(args))).await else {
        return Err(out_of_step());
    };
    match submission_outcome(out?) {
        Ok(unfiled) => {
            if let Some(reason) = unfiled {
                warn!("sent message {email} not filed out of Drafts: {reason}");
            }
            Ok(())
        }
        Err(err) => {
            let JmapSendReply::Destroy(destroyed) =
                call(io, JmapSendAsk::Destroy(email.clone())).await
            else {
                return Err(out_of_step());
            };
            if let Err(err) = destroyed {
                warn!("draft {email} left behind: {err}");
            }
            Err(SendFailure::unsent(err))
        }
    }
}

/// Asks one call, answering its reply.
async fn call(io: Io<JmapSendCall>, ask: JmapSendAsk) -> JmapSendReply {
    io.r#yield::<JmapSendCall, _, _>(ask, identity).await
}

/// A reply of another call than the one asked: nothing more is asked.
fn out_of_step() -> SendFailure {
    SendFailure::unsent("JMAP send answered out of step")
}

#[cfg(test)]
mod tests;
