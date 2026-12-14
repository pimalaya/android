//! # SMTP
//!
//! SMTP submission: one message handed over through io-smtp's commands
//! ([`SmtpRun`]) on the catalogue, how an IMAP account's session sends
//! ([`super::session`]).
//!
//! Unlike IMAP, nothing is held between two sends: a send is a whole
//! session (greeting, EHLO, authentication, envelope, data), opened and
//! closed per call.
//!
//! Implicit TLS behind `smtps://`, STARTTLS behind `smtp://` (RFC 3207):
//! the plain socket carries the greeting, `EHLO` and `STARTTLS` and nothing
//! else, the transport upgrading it before anything is authenticated.

use core::{
    error::Error,
    fmt::{Display, Formatter, Result as FmtResult},
};

use io_free::{
    buffer::{Handle, ReadBuffers},
    run::Run,
};
use io_net::NetAsk;
use io_smtp::{
    client::{SmtpRun, SmtpSession as SmtpCommands, error::SmtpClientError},
    message::{SmtpMessageSendError, SmtpMessageSendOptions},
    rfc5321::{
        data::SmtpDataError, ehlo_domain::SmtpEhloDomain, local_part::SmtpLocalPart,
        mailbox::SmtpMailbox, path::SmtpForwardPath, path::SmtpReversePath,
        syntax_error::SmtpSyntaxError,
    },
    sasl::{
        auth_plain::{SmtpAuthPlainOptions, smtp_auth_plain},
        auth_xoauth2::{SmtpAuthXoauth2Options, smtp_auth_xoauth2},
    },
    send::{SMTP_MAX_REPLY_LEN, SmtpCommandError, SmtpCommandFailure},
};
use log::debug;
use secrecy::SecretString;
use url::Url;

use crate::{
    app::AppWithBuffers,
    client::{Auth, Client, Host, url_user},
    error::{BridgeError, chain, host_failure},
    mail::compose::Composed,
};

/// What the app calls itself in `EHLO`.
///
/// A phone has no name a server could resolve, and RFC 5321 section 4.1.4
/// tells a server not to refuse a message over it; a literal name says
/// what this is rather than claiming a domain that does not exist.
const EHLO_DOMAIN: &str = "pimalaya.android";

/// The size the read buffer starts at, in octets.
const READ_BUFFER_SIZE: usize = 4 * 1024;

/// One SMTP session: the call's client and the URL its socket is keyed by.
pub struct SmtpSession<'a, H> {
    client: &'a mut Client<H>,
    url: String,
    /// The octets read past the last reply, the next command's.
    buffers: ReadBuffers,
    /// The stream the commands run on, lost once one lost it.
    commands: SmtpCommands,
}

impl<'a, H: Host> SmtpSession<'a, H> {
    /// A session over `client` to the server at `url`, not yet connected.
    pub fn new(client: &'a mut Client<H>, url: &Url) -> Self {
        Self {
            client,
            url: url.to_string(),
            buffers: ReadBuffers::new(READ_BUFFER_SIZE, 2 * SMTP_MAX_REPLY_LEN),
            commands: SmtpCommands {
                handle: Handle(0),
                lost: false,
            },
        }
    }

    /// Runs `command` on the catalogue over the client's stream for the
    /// URL and the session's read buffers, borrowed.
    fn on_app<T>(
        &mut self,
        command: impl FnOnce(&mut AppWithBuffers<'_, '_>, &mut SmtpCommands) -> T,
    ) -> T {
        let Self {
            client,
            url,
            buffers,
            commands,
        } = self;

        client.app(|app| {
            commands.handle = app.modules.net.open(url, false);
            command(&mut app.with_buffers(buffers), commands)
        })
    }

    /// Runs `command` to completion, the transport's failure as it came
    /// and the command's read as its chain of messages.
    fn run<T, E>(
        &mut self,
        command: impl FnOnce(&mut AppWithBuffers<'_, '_>, &mut SmtpCommands) -> Result<T, E>,
    ) -> Result<T, BridgeError>
    where
        E: Error + 'static,
    {
        self.on_app(command)
            .map_err(|err| match host_failure(&err) {
                Some(wire) => wire.clone(),
                None => chain(&err).into(),
            })
    }

    /// Consumes the greeting, says hello, upgrades an `smtp://` session to
    /// TLS, then authenticates.
    ///
    /// AUTH PLAIN for a password, as on the IMAP side, and XOAUTH2 for a
    /// token as the user the URL names.
    fn connect(&mut self, auth: &Auth) -> Result<(), BridgeError> {
        self.run(|app, smtp| app.smtp_greeting_get(smtp))?;
        self.run(|app, smtp| app.smtp_ehlo(smtp, domain()))?;

        if self.url.starts_with("smtp://") {
            let url = Url::parse(&self.url).map_err(|err| err.to_string())?;
            let host = url.host_str().unwrap_or_default().to_string();

            // NOTE: RFC 3207 section 6 forbids anything past the 220, so
            // more is an injection, refused before it crosses the upgrade.
            self.run(|app, smtp| app.smtp_start_tls(smtp))?;
            self.run(|app, smtp| app.run(|io| io.tls_upgrade(smtp.handle, host, Vec::new())))?;
            // NOTE: the session restarts with the upgrade (RFC 3207
            // section 4.2), so the server is asked again what it offers.
            self.run(|app, smtp| app.smtp_ehlo(smtp, domain()))?;
        }

        let password = SecretString::from(auth.secret().to_string());
        let ehlo = domain();
        let signed = match *auth {
            Auth::Bearer(_) => {
                let user = url_user(&self.url)?;
                let options = SmtpAuthXoauth2Options::default();
                self.run(|app, smtp| {
                    let handle = smtp.handle;
                    app.run(|io| smtp_auth_xoauth2(io, handle, &user, &password, &ehlo, &options))
                })
            }
            Auth::Basic { login, .. } => {
                let options = SmtpAuthPlainOptions::default();
                self.run(|app, smtp| {
                    let handle = smtp.handle;
                    app.run(|io| {
                        smtp_auth_plain(io, handle, None, login, &password, &ehlo, &options)
                    })
                })
            }
        };

        // NOTE: the credential refused, the 401 of the HTTP backends as IMAP's.
        signed.map_err(|err| BridgeError {
            message: err.message,
            status: Some(401),
            ..Default::default()
        })
    }

    /// Hands one composed message over, then closes the session.
    ///
    /// The envelope is the composition's, as headers name no blind copy. The
    /// failure stays typed: the queue parks or retries, and a string cannot
    /// say which. A refusal is the verdict even when the transport then
    /// lost the `RSET`.
    fn submit(&mut self, composed: &Composed) -> Result<(), SmtpSendError> {
        let (sender, recipients) = envelope(composed)?;
        let options = SmtpMessageSendOptions::default();
        let message = &composed.message;
        let sent = self
            .on_app(|app, smtp| app.smtp_message_send(smtp, sender, recipients, message, options));

        if let Err(err) = sent {
            return Err(send_failure(err, self.client.written()));
        }

        // NOTE: QUIT, as the transport pools by origin and the next send
        // would meet a connection the server half forgot. The message was
        // accepted: a failed QUIT is no failed send, which would resend it.
        if let Err(err) = self.run(|app, smtp| app.smtp_quit(smtp)) {
            debug!("quit after an accepted message failed: {err}");
        }
        Ok(())
    }

    /// Ends a session a send failed on, so the next send opens its own:
    /// left open, the transport would hand that send a connection waiting
    /// for a command, never a greeting.
    ///
    /// `QUIT` first where the server answered (RFC 5321 section 4.1.1.10),
    /// none where the message may have gone with no verdict read, whose
    /// connection is in no known state.
    fn abandon(&mut self, err: &SmtpSendError) {
        if err.quits_before_reset()
            && let Err(quit) = self.run(|app, smtp| app.smtp_quit(smtp))
        {
            debug!("quit after a failed send failed: {quit}");
        }
        self.client.reset(&self.url);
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

    /// Whether the session a send failed on is ended with `QUIT` before its
    /// connection is dropped: where the server answered, none where the
    /// message may have gone with no verdict read, whose connection is in
    /// no known state (RFC 5321 section 4.1.1.10).
    fn quits_before_reset(&self) -> bool {
        !self.is_uncertain()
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
    let mut session = SmtpSession::new(client, url);
    session.connect(auth)?;
    // NOTE: as after a send, so the pooled connection is not left half
    // open; the credential was taken, which is all this asks.
    if let Err(err) = session.run(|app, smtp| app.smtp_quit(smtp)) {
        debug!("quit after a sign-in check failed: {err}");
    }
    Ok(())
}

/// Connects, authenticates, submits one message and closes.
pub fn send<H: Host>(
    client: &mut Client<H>,
    url: &Url,
    auth: &Auth,
    composed: &Composed,
) -> Result<(), SmtpSendError> {
    let mut session = SmtpSession::new(client, url);
    let sent = session
        .connect(auth)
        .map_err(SmtpSendError::connecting)
        .and_then(|()| session.submit(composed));
    if let Err(err) = &sent {
        session.abandon(err);
    }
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

    /// A send that failed with a verdict read ends its session with `QUIT`
    /// before the connection drops, so the next send meets a greeting; one
    /// that may have gone, its connection in no known state, sends nothing.
    #[test]
    fn a_submission_refused_leaves_the_next_one_sent() {
        assert!(SmtpSendError::Refused("550".into()).quits_before_reset());
        assert!(SmtpSendError::Transient("451".into()).quits_before_reset());
        assert!(SmtpSendError::SignIn("535".into()).quits_before_reset());
        assert!(!SmtpSendError::Uncertain("lost".into()).quits_before_reset());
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
