//! # SMTP
//!
//! SMTP submission: one message handed over to an account's server, how an
//! IMAP account's session sends ([`super::session`]).
//!
//! Unlike IMAP, nothing is held between two sends: a send is a whole
//! session (greeting, EHLO, authentication, envelope, data), which
//! io-pim's endpoint over io-smtp's binding opens and closes per call. The
//! message goes by io-smtp's own command on that session ([`SmtpRun`]): the
//! binding's submission reads the envelope off the headers, which name no
//! blind copy, where a composition states its own.
//!
//! Implicit TLS behind `smtps://`, STARTTLS behind `smtp://` (RFC 3207):
//! the plain socket carries the greeting, `EHLO` and `STARTTLS` and nothing
//! else, the transport upgrading it before anything is authenticated.

use core::fmt::{Display, Formatter, Result as FmtResult};

use io_free::run::Run;
use io_pim::endpoint::{PimEndpoint, PimEndpointSession, PimMemo};
use io_smtp::{
    client::{SmtpRun, error::SmtpClientError},
    message::{SmtpMessageSendError, SmtpMessageSendOptions},
    pim::SmtpPimConfig,
    rfc5321::{
        data::SmtpDataError, ehlo_domain::SmtpEhloDomain, local_part::SmtpLocalPart,
        mailbox::SmtpMailbox, path::SmtpForwardPath, path::SmtpReversePath,
        syntax_error::SmtpSyntaxError,
    },
    send::{SMTP_MAX_REPLY_LEN, SmtpCommandError, SmtpCommandFailure},
    session::{SmtpSessionOpenOptions, transport::SmtpSessionTransport},
};
use log::debug;
use url::Url;

use crate::{
    app::SessionStreams,
    client::{Auth, Client, Host, trust::require_tls},
    error::{BridgeError, chain, host_failure},
    mail::{compose::Composed, port, sasl, secret},
};

/// What the app calls itself in `EHLO`.
///
/// A phone has no name a server could resolve, and RFC 5321 section 4.1.4
/// tells a server not to refuse a message over it; a literal name says
/// what this is rather than claiming a domain that does not exist.
const EHLO_DOMAIN: &str = "pimalaya.android";

/// The size the read buffer starts at, in octets.
const READ_BUFFER_SIZE: usize = 4 * 1024;

/// One SMTP session signed in: the call's client, the stream open on it
/// and the endpoint holding the session.
pub struct SmtpSession<'a, H> {
    client: &'a mut Client<H>,
    streams: SessionStreams,
    endpoint: PimEndpoint<SmtpPimConfig>,
}

impl<'a, H: Host> SmtpSession<'a, H> {
    /// Connects to the server at `url` and signs in with `auth`, an
    /// `smtp://` session upgraded to TLS first.
    ///
    /// AUTH PLAIN for a password, as on the IMAP side, and XOAUTH2 for a
    /// token as the user the URL names. A session that does not open leaves
    /// no connection behind.
    fn open(client: &'a mut Client<H>, url: &Url, auth: &Auth) -> Result<Self, BridgeError> {
        require_tls(url.as_str())?;

        let host = url.host_str().unwrap_or_default().to_string();
        let port = port(url);
        let starttls = url.scheme() == "smtp";
        let config = SmtpPimConfig {
            transport: match starttls {
                true => SmtpSessionTransport::Tcp { host, port },
                false => SmtpSessionTransport::Tls { host, port },
            },
            domain: domain(),
            session: SmtpSessionOpenOptions {
                starttls,
                ..Default::default()
            },
            sasl: Some(sasl(url, auth)?),
        };

        let mut streams = SessionStreams::new(READ_BUFFER_SIZE, 2 * SMTP_MAX_REPLY_LEN);
        let mut endpoint = PimEndpoint::new(config, Some(secret(auth)));
        let mut memo = PimMemo::new();
        let opened = client.session_app(&mut streams, |app| {
            app.run(|io| endpoint.open(io, &mut memo))
        });

        match opened {
            Ok(()) => Ok(Self {
                client,
                streams,
                endpoint,
            }),
            Err(err) => Err(streams.opening_failure(&err)),
        }
    }

    /// Hands one composed message over.
    ///
    /// The envelope is the composition's, as headers name no blind copy. The
    /// failure stays typed: the queue parks or retries, and a string cannot
    /// say which. A refusal is the verdict even when the transport then
    /// lost the `RSET`.
    fn submit(&mut self, composed: &Composed) -> Result<(), SmtpSendError> {
        let (sender, recipients) = envelope(composed)?;
        let options = SmtpMessageSendOptions::default();
        let message = &composed.message;

        let session = self.endpoint.session_mut();
        let session = session.ok_or_else(|| SmtpSendError::Transient("No SMTP session".into()))?;
        let sent = self.client.session_app(&mut self.streams, |app| {
            app.smtp_message_send(session, sender, recipients, message, options)
        });

        sent.map(drop)
            .map_err(|err| send_failure(err, self.client.written()))
    }

    /// Ends the session, `QUIT` first (RFC 5321 section 4.1.1.10) unless its
    /// connection is lost, as it is once a reply was not read whole, so the
    /// next send meets a greeting.
    ///
    /// A failed QUIT is no failed send, which would resend an accepted
    /// message.
    fn close(mut self) {
        let endpoint = &mut self.endpoint;
        let closed = self
            .client
            .session_app(&mut self.streams, |app| app.run(|io| endpoint.close(io)));
        if let Err(err) = closed {
            debug!("smtp session not closed cleanly: {err}");
        }
    }
}

/// Why one submission failed, in the only terms the outbox cares about.
///
/// It picks the queue's answer: a message the server refused is parked
/// with what it said, anything else stays pending for the next drain.
#[derive(Debug)]
pub enum SmtpSendError {
    /// The server refused this message, and would refuse it again, or its
    /// envelope holds an address SMTP cannot spell.
    Refused(String),
    /// The server refused the credential, the message kept for later.
    SignIn(String),
    /// Anything else: no network, TLS, a 4yz reply.
    Transient(String),
    /// The whole message went over and no verdict came back: sending it
    /// again may deliver it twice.
    Uncertain(String),
}

impl SmtpSendError {
    /// Whether another attempt would only earn a second refusal.
    pub fn is_permanent(&self) -> bool {
        matches!(self, Self::Refused(_))
    }

    /// Whether the message may have been taken although the send failed.
    pub fn is_uncertain(&self) -> bool {
        matches!(self, Self::Uncertain(_))
    }

    /// Whether the server refused the credential.
    pub fn is_sign_in(&self) -> bool {
        matches!(self, Self::SignIn(_))
    }

    /// A session that did not open: the credential refused, or transient.
    fn connecting(err: BridgeError) -> Self {
        match err.status {
            Some(401) => Self::SignIn(err.message),
            _ => Self::Transient(err.message),
        }
    }

    /// A failure with no reply, before the message was handed over
    /// (transient) or after (uncertain).
    fn lost(err: impl Display, handed_over: bool) -> Self {
        match handed_over {
            true => Self::Uncertain(err.to_string()),
            false => Self::Transient(err.to_string()),
        }
    }
}

impl Display for SmtpSendError {
    fn fmt(&self, formatter: &mut Formatter<'_>) -> FmtResult {
        match self {
            Self::Refused(message)
            | Self::SignIn(message)
            | Self::Transient(message)
            | Self::Uncertain(message) => formatter.write_str(message),
        }
    }
}

/// The envelope of `composed`: its sender and recipients as SMTP spells
/// them, the blind ones included, refused when an address is none SMTP
/// takes, as no later try spells it better.
fn envelope(
    composed: &Composed,
) -> Result<(SmtpReversePath<'_>, Vec<SmtpForwardPath<'_>>), SmtpSendError> {
    let unspelled = |err: BridgeError| SmtpSendError::Refused(err.message);
    let sender = mailbox(&composed.sender).map_err(unspelled)?;

    let mut recipients = Vec::with_capacity(composed.recipients.len());
    for recipient in &composed.recipients {
        let recipient = mailbox(recipient).map_err(unspelled)?;
        recipients.push(SmtpForwardPath::from(recipient));
    }

    Ok((SmtpReversePath::from(sender), recipients))
}

/// A failed submission as the queue reads it, `written` the last octets
/// the session wrote ([`Client::written`]).
///
/// A reply code is the verdict ([`refusal`]), even when the transport then
/// lost the `RSET`; with none, the transport's failure or the command's is
/// a retry before the final `.` was handed over, uncertain past it.
fn send_failure(err: SmtpClientError, written: &[u8]) -> SmtpSendError {
    let handed_over = handed(written);
    let code = match &err {
        SmtpClientError::MessageSend(err) => reply_code(err),
        _ => 0,
    };
    let wire = host_failure(&err).filter(|_| code == 0).cloned();
    match (wire, err) {
        (Some(wire), _) => SmtpSendError::lost(wire, handed_over),
        (None, SmtpClientError::MessageSend(err)) => refusal(err, handed_over),
        (None, err) => SmtpSendError::lost(chain(&err), handed_over),
    }
}

/// One send failure as the queue reads it.
///
/// A 5yz reply is the server's final word, parked, unless it names a
/// sending limit ([`names_a_sending_limit`]), which the account outlives;
/// a 4yz asks for the message later (RFC 5321 section 4.2.1), pending. No
/// reply code is no verdict: a retry before the message was
/// `handed_over`, uncertain after.
fn refusal(err: SmtpMessageSendError, handed_over: bool) -> SmtpSendError {
    let code = reply_code(&err);
    let text = match &err {
        SmtpMessageSendError::ResetFailed { failure, .. } => {
            format!("{}, and the RSET after it failed", chain(&**failure))
        }
        err => chain(err),
    };

    if (500..600).contains(&code) && names_a_sending_limit(&text) {
        SmtpSendError::Transient(text)
    } else if (500..600).contains(&code) {
        SmtpSendError::Refused(text)
    } else if code == 0 {
        SmtpSendError::lost(text, handed_over)
    } else {
        SmtpSendError::Transient(text)
    }
}

/// The reply code a send was refused with, that of the refusal an RSET
/// followed, 0 for none.
fn reply_code(err: &SmtpMessageSendError) -> u16 {
    match err {
        SmtpMessageSendError::MailFrom(SmtpCommandError {
            failure: SmtpCommandFailure::Rejected { code, .. },
            ..
        })
        | SmtpMessageSendError::RcptTo {
            error:
                SmtpCommandError {
                    failure: SmtpCommandFailure::Rejected { code, .. },
                    ..
                },
            ..
        }
        | SmtpMessageSendError::Data(SmtpDataError::CommandRejected { code, .. })
        | SmtpMessageSendError::Data(SmtpDataError::BodyRejected { code, .. }) => *code,
        // NOTE: one recipient asked to wait keeps the message waiting.
        SmtpMessageSendError::NoRecipient(refusals) => {
            let codes = refusals.iter().map(|refusal| refusal.code);
            codes.min().unwrap_or(0)
        }
        SmtpMessageSendError::ResetFailed { failure, .. } => reply_code(failure),
        SmtpMessageSendError::MailFrom(SmtpCommandError {
            failure: SmtpCommandFailure::Send(_),
            ..
        })
        | SmtpMessageSendError::RcptTo {
            error:
                SmtpCommandError {
                    failure: SmtpCommandFailure::Send(_),
                    ..
                },
            ..
        }
        | SmtpMessageSendError::Data(_) => 0,
    }
}

/// Enhanced status codes (RFC 3463) naming a sending rate or quota alone:
/// Gmail's daily limit, Microsoft's recipient and submission limits.
const SENDING_LIMIT_CODES: [&str; 5] = ["5.4.5", "5.1.90", "5.7.232", "5.7.233", "5.7.236"];

/// Wording of a sending rate or quota refusal under an ambiguous code.
const SENDING_LIMIT_WORDS: [&str; 5] = [
    "submissionquotaexceeded",
    "submission quota",
    "sending limit exceeded",
    "rate limited",
    "daily limit for message recipients",
];

/// Whether a refusal's text names a sending rate or quota: the account's
/// state, not the message's, which a later drain may send.
fn names_a_sending_limit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    text.split_ascii_whitespace()
        .any(|word| SENDING_LIMIT_CODES.contains(&word))
        || SENDING_LIMIT_WORDS
            .iter()
            .any(|words| lower.contains(words))
}

/// Whether a write carries the end of a message's data, its final `.`
/// line (RFC 5321 section 4.1.1.4).
fn handed(bytes: &[u8]) -> bool {
    bytes.ends_with(b"\r\n.\r\n")
}

/// The `EHLO` name, built per use as the type borrows and two coroutines
/// want one.
fn domain() -> SmtpEhloDomain<'static> {
    SmtpEhloDomain::try_from(EHLO_DOMAIN).expect("a valid EHLO name")
}

/// One address as the envelope spells it, a bare local part needing
/// quotes quoted, refused when it is none SMTP takes.
fn mailbox(address: &str) -> Result<SmtpMailbox<'_>, BridgeError> {
    let refused = |err: SmtpSyntaxError| {
        BridgeError::from(format!("`{address}` is not an email address: {err}"))
    };

    if let Ok(mailbox) = SmtpMailbox::try_from(address) {
        return Ok(mailbox);
    }

    let (local, domain) = address
        .rsplit_once('@')
        .filter(|(local, _)| !local.is_empty())
        .ok_or_else(|| refused(SmtpSyntaxError::Mailbox))?;

    Ok(SmtpMailbox {
        local_part: SmtpLocalPart::quote(local).map_err(refused)?,
        domain: SmtpEhloDomain::try_from(domain).map_err(refused)?,
    })
}

/// Connects and authenticates, then closes, sending nothing: whether the
/// server takes the credential, as the setup asks before saving it.
pub fn check<H: Host>(client: &mut Client<H>, url: &Url, auth: &Auth) -> Result<(), BridgeError> {
    SmtpSession::open(client, url, auth)?.close();
    Ok(())
}

/// Connects, authenticates, submits one message and closes.
pub fn send<H: Host>(
    client: &mut Client<H>,
    url: &Url,
    auth: &Auth,
    composed: &Composed,
) -> Result<(), SmtpSendError> {
    let session = SmtpSession::open(client, url, auth);
    let mut session = session.map_err(SmtpSendError::connecting)?;
    let sent = session.submit(composed);
    session.close();
    sent
}

#[cfg(test)]
mod tests {
    use io_net::NetError;
    use io_smtp::{
        client::error::SmtpClientError,
        message::{SmtpMessageSendError, SmtpMessageSendRefusal},
        rfc5321::{data::SmtpDataError, path::SmtpForwardPath},
        send::{SmtpCommandError, SmtpCommandFailure, SmtpCommandSendError},
    };

    use crate::{
        error::BridgeError,
        mail::{
            compose::Composed,
            smtp::{
                EHLO_DOMAIN, SmtpSendError, domain, envelope, handed, mailbox, refusal,
                send_failure,
            },
        },
    };

    /// The server refusing one recipient with `code`.
    fn rcpt_refused(address: &'static str, code: u16) -> SmtpMessageSendError {
        rcpt_failed(
            address,
            SmtpCommandFailure::Rejected {
                code,
                message: "No such recipient".into(),
            },
        )
    }

    /// The `RCPT` of one recipient failing as `failure` says.
    fn rcpt_failed(address: &'static str, failure: SmtpCommandFailure) -> SmtpMessageSendError {
        SmtpMessageSendError::RcptTo {
            forward_path: Box::new(SmtpForwardPath::from(mailbox(address).unwrap())),
            error: SmtpCommandError {
                command: "RCPT TO",
                failure,
            },
        }
    }

    /// The app's transport failing a read, as its net module hands it over.
    fn wire(message: &str) -> SmtpCommandSendError {
        SmtpCommandSendError::Net(NetError::failed(BridgeError::from(message)))
    }

    #[test]
    fn a_refused_credential_keeps_the_message_and_signs_in_again() {
        let refused = SmtpSendError::connecting(BridgeError {
            message: "535 5.7.8 Authentication failed".into(),
            status: Some(401),
            ..Default::default()
        });
        assert!(refused.is_sign_in());
        assert!(!refused.is_permanent() && !refused.is_uncertain());

        let lost = SmtpSendError::connecting("Connection reset".into());
        assert!(!lost.is_sign_in());
    }

    #[test]
    fn a_5yz_reply_is_the_servers_last_word() {
        let refused = refusal(rcpt_refused("bob@example.org", 550), false);

        assert!(refused.is_permanent(), "expected a refusal");
    }

    /// The parked row says which recipient the server would not take.
    #[test]
    fn a_refused_recipient_is_named() {
        let refused = refusal(rcpt_refused("bob@example.org", 550), false);

        assert_eq!(
            refused.to_string(),
            "Recipient <bob@example.org>: SMTP RCPT TO failed: rejected 550 No such recipient"
        );
    }

    /// Every recipient refused: for good only when none asked to wait.
    #[test]
    fn recipients_all_refused_wait_when_one_may_come_back() {
        let refusals = |codes: &[u16]| {
            let refusals = codes.iter().map(|code| SmtpMessageSendRefusal {
                forward_path: SmtpForwardPath::from(mailbox("bob@example.org").unwrap()),
                code: *code,
                message: "No".into(),
            });
            SmtpMessageSendError::NoRecipient(refusals.collect())
        };

        assert!(refusal(refusals(&[550, 551]), false).is_permanent());
        assert!(!refusal(refusals(&[550, 450]), false).is_permanent());
        assert!(!refusal(refusals(&[550, 450]), false).is_uncertain());
    }

    /// An address goes out as SMTP spells it, a bare local part that needs
    /// quotes quoted.
    #[test]
    fn an_address_is_spelled_for_the_envelope() {
        let spelled = |address: &str| mailbox(address).unwrap().to_string();

        assert_eq!(spelled("alice@example.org"), "alice@example.org");
        assert_eq!(spelled("jörg@bücher.example"), "jörg@bücher.example");
        assert_eq!(
            spelled(r#""john doe"@example.org"#),
            r#""john doe"@example.org"#
        );
        assert_eq!(spelled("john doe@example.org"), r#""john doe"@example.org"#);
    }

    /// A line break in an address would add a command to the session.
    #[test]
    fn an_address_adding_a_line_is_refused() {
        for address in [
            "alice@example.org>\r\nRCPT TO:<eve@example.org",
            "alice\r\nRSET@example.org",
            "alice@example.org\n",
            "alice",
            "alice@",
            "@example.org",
        ] {
            let err = mailbox(address).unwrap_err();
            assert!(
                err.message.contains("is not an email address"),
                "{address:?}: {}",
                err.message
            );
        }
    }

    #[test]
    fn the_hello_name_is_one_smtp_takes() {
        assert_eq!(domain().to_string(), EHLO_DOMAIN);
    }

    #[test]
    fn a_4yz_reply_asks_for_the_same_message_later() {
        let err = SmtpMessageSendError::MailFrom(SmtpCommandError {
            command: "MAIL FROM",
            failure: SmtpCommandFailure::Rejected {
                code: 450,
                message: "Mailbox busy".into(),
            },
        });

        assert!(
            !refusal(err, false).is_permanent(),
            "a temporary reply keeps the message queued"
        );
    }

    #[test]
    fn a_rejected_body_is_read_the_same_way_as_a_rejected_command() {
        let err = SmtpMessageSendError::Data(SmtpDataError::BodyRejected {
            code: 552,
            message: "Message too large".into(),
        });

        assert!(
            refusal(err, false).is_permanent(),
            "the verdict is the reply code, whichever step earned it"
        );
    }

    /// The connection ending after the final dot leaves no telling whether
    /// the server took the message; before it, nothing was handed over.
    #[test]
    fn a_reply_lost_after_the_data_is_uncertain() {
        let eof = || SmtpMessageSendError::Data(SmtpDataError::Send(SmtpCommandSendError::Eof));

        assert!(refusal(eof(), true).is_uncertain());
        assert!(!refusal(eof(), false).is_uncertain());
        assert!(!refusal(eof(), false).is_permanent());

        let busy = SmtpMessageSendError::Data(SmtpDataError::BodyRejected {
            code: 451,
            message: "Try later".into(),
        });
        assert!(
            !refusal(busy, true).is_uncertain(),
            "a 4yz reply says the message was not taken"
        );
    }

    #[test]
    fn the_final_dot_hands_the_message_over() {
        assert!(handed(b"Subject: x\r\n\r\n..hello\r\n.\r\n"));
        assert!(!handed(b"DATA\r\n"));
        assert!(!handed(b"RCPT TO:<a@b.c>\r\n"));
    }

    /// An address SMTP cannot spell parks its message, nothing sent; the
    /// blind recipients ride in the envelope beside the others.
    #[test]
    fn an_envelope_smtp_cannot_spell_is_refused_unsent() {
        let composed = |recipients: &[&str]| Composed {
            message: b"Subject: x\r\n\r\n".to_vec(),
            sender: "jane@example.org".into(),
            recipients: recipients.iter().map(|to| to.to_string()).collect(),
        };

        let unspelled = composed(&["ada@example.org", "bob@exa mple.org"]);
        let err = envelope(&unspelled).err().unwrap();
        assert!(err.is_permanent());
        assert_eq!(
            err.to_string(),
            "`bob@exa mple.org` is not an email address: Invalid SMTP domain"
        );

        let spelled = composed(&["ada@example.org", "blind@example.org"]);
        let (sender, recipients) = envelope(&spelled).unwrap();
        assert_eq!(sender.to_string(), "<jane@example.org>");
        let recipients: Vec<String> = recipients.iter().map(ToString::to_string).collect();
        assert_eq!(recipients, ["<ada@example.org>", "<blind@example.org>"]);
    }

    /// A reply the transport loses past the final dot leaves no telling
    /// whether the server took the message; lost at the envelope, nothing
    /// was handed over and the message waits.
    #[test]
    fn a_reply_lost_to_the_transport_is_uncertain_past_the_data_alone() {
        let data = SmtpMessageSendError::Data(SmtpDataError::Send(wire("Read timed out")));
        let data = send_failure(SmtpClientError::MessageSend(data), b"hi\r\n.\r\n");
        assert!(data.is_uncertain(), "{data}");
        assert_eq!(data.to_string(), "Read timed out");

        let rcpt = rcpt_failed(
            "bob@example.org",
            SmtpCommandFailure::Send(wire("Read timed out")),
        );
        let written = b"RCPT TO:<bob@example.org>\r\n";
        let rcpt = send_failure(SmtpClientError::MessageSend(rcpt), written);
        assert!(!rcpt.is_uncertain() && !rcpt.is_permanent(), "{rcpt}");

        let lost = send_failure(SmtpClientError::ConnectionLost, b"DATA\r\n");
        assert!(!lost.is_uncertain() && !lost.is_permanent(), "{lost}");
    }

    /// A sending limit refused at `RCPT`, the `RSET` after it unread: the
    /// limit is read in the refusal, and the message waits.
    #[test]
    fn a_sending_limit_behind_a_failed_rset_keeps_the_message_queued() {
        let limited = rcpt_failed(
            "limited@example.org",
            SmtpCommandFailure::Rejected {
                code: 550,
                message: "5.4.5 Daily user sending limit exceeded".into(),
            },
        );
        let reset = SmtpMessageSendError::ResetFailed {
            failure: Box::new(limited),
            cause: SmtpCommandSendError::Eof,
        };

        let limited = refusal(reset, false);

        assert!(
            !limited.is_permanent() && !limited.is_uncertain(),
            "{limited}"
        );
    }

    /// A recipient refused for good, the `RSET` after it lost by the
    /// transport: the refusal is the verdict, and the message is parked.
    #[test]
    fn a_refusal_behind_an_rset_the_transport_lost_is_parked() {
        let reset = SmtpMessageSendError::ResetFailed {
            failure: Box::new(rcpt_refused("refused@example.org", 550)),
            cause: wire("Connection reset"),
        };

        let refused = send_failure(SmtpClientError::MessageSend(reset), b"RSET\r\n");

        assert!(refused.is_permanent(), "{refused}");
    }

    /// A 5yz naming a sending limit (Gmail's 5.4.5, Microsoft's 5.7.232 and
    /// their wording) keeps the message queued: the account may send again
    /// later, where any other 5yz is the server's last word.
    #[test]
    fn a_sending_limit_keeps_the_message_queued() {
        let gmail = rcpt_failed(
            "limited@example.org",
            SmtpCommandFailure::Rejected {
                code: 550,
                message: "5.4.5 Daily user sending limit exceeded".into(),
            },
        );
        let limited = refusal(gmail, false);
        assert!(!limited.is_permanent(), "{limited}");
        assert!(!limited.is_uncertain(), "{limited}");

        let microsoft = SmtpMessageSendError::Data(SmtpDataError::BodyRejected {
            code: 554,
            message: "5.7.232 Your message can't be sent because your trial tenant has \
                      exceeded its daily limit for message recipients"
                .into(),
        });
        assert!(!refusal(microsoft, true).is_permanent());
    }
}
