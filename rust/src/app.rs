//! # Catalogue
//!
//! The bridge's one catalogue, declared with io-free's `app!`: the Java
//! transport as its net module ([`net`]), the IMAP body sink ([`body`]),
//! io-random-std as its random module, which draws the tag of each
//! IMAP command and the SCRAM client nonce io-imap and io-smtp ask for
//! from the operating system's secure source, the system's clocks with
//! the app's own waits as its time module ([`time`]), and a process module
//! running nothing ([`process`]), as an io-pim endpoint asks for one. Every
//! coroutine of the bridge runs on an [`App`], with `app.run` or a
//! library's extension trait.
//!
//! An `App` lives for one run on a native call's [`Client`], built by
//! [`Client::app`] from the client itself, the only thing its net and time
//! modules are configured with. A session spanning calls keeps its streams
//! and their read buffers ([`SessionStreams`]) and lends them to the `App`
//! of each call ([`Client::session_app`]): a handle opened in one call is
//! the same stream in the next, and a command cut off marks its buffer
//! where the session's next command looks.
//!
//! [`net`]: crate::client::net
//! [`body`]: crate::mail::imap::body

pub mod process;
pub mod time;

use io_free::{
    app,
    buffer::{Handle, HostBuffers, ReadBuffers},
};
use io_pim::error::PimError;

use crate::{
    client::{
        Client, Host,
        net::{Streams, Wire},
    },
    error::BridgeError,
};

app! {
    net: crate::client::net;
    body: crate::mail::imap::body;
    random: crate::app::random;
    time: crate::app::time;
    process: crate::app::process;
}

/// The random module: io-random-std's.
pub use io_random_std as random;

impl<H: Host> Client<H> {
    /// Runs `f` on a catalogue whose net and time modules are over this
    /// client.
    pub fn app<T>(&mut self, f: impl FnOnce(&mut App<'_>) -> T) -> T {
        let mut streams = Streams::default();
        let wire = Wire::new(self, &mut streams);
        let mut app = App::new(&wire);
        f(&mut app)
    }

    /// [`Self::app`] over the streams of a session, and their buffers.
    pub fn session_app<T>(
        &mut self,
        session: &mut SessionStreams,
        f: impl FnOnce(&mut AppWithBuffers<'_, '_>) -> T,
    ) -> T {
        let wire = Wire::new(self, &mut session.streams);
        let mut app = App::new(&wire);
        f(&mut app.with_buffers(&mut session.buffers))
    }
}

/// The streams of a session spanning native calls: their table, by the
/// handles the session keeps, and what was read of each.
pub struct SessionStreams {
    streams: Streams,
    buffers: ReadBuffers,
}

impl SessionStreams {
    /// No stream yet, each read buffer from `capacity` up to `limit`.
    pub fn new(capacity: usize, limit: usize) -> Self {
        Self {
            streams: Streams::default(),
            buffers: ReadBuffers::new(capacity, limit),
        }
    }

    /// Whether an answer may still come on `handle` that nobody reads.
    pub fn out_of_step(&self, handle: Handle) -> bool {
        self.buffers.out_of_step(handle)
    }

    /// Marks `handle` left inside an answer: refused any byte until closed.
    pub fn mark_out_of_step(&mut self, handle: Handle) {
        self.buffers.mark_out_of_step(handle);
    }

    /// Why a session did not open: the transport's own failure where it
    /// failed, else `err` with its causes; status 401 once its sign-in
    /// began, whatever failed it.
    pub fn opening_failure(&mut self, err: &PimError) -> BridgeError {
        let opening = self.streams.opening();
        let mut failure = opening.failure.unwrap_or_else(|| {
            let mut message = err.text.clone();
            for source in &err.sources {
                message.push_str(": ");
                message.push_str(source);
            }
            message.into()
        });
        if opening.signing {
            failure.status = Some(401);
        }
        failure
    }
}

#[cfg(test)]
mod tests {
    use io_free::run::Run;
    use io_gmail::pim::GmailPimConfig;
    use io_imap::{
        client::{ImapRun, error::ImapClientError},
        pim::ImapPimConfig,
        session::ImapSessionTransport,
    };
    use io_jmap::pim::JmapPimConfig;
    use io_msgraph::pim::MsgraphPimConfig;
    use io_net::NetAsk;
    use io_pim::{
        endpoint::{
            PimEndpoint, PimEndpointEnvelopeList, PimEndpointFlagWrite, PimEndpointMailboxList,
            PimEndpointMessageAdd, PimEndpointMessageCopy, PimEndpointMessageGet,
            PimEndpointMessageMove, PimEndpointSession, PimEndpointSubmit, PimMemo,
        },
        mail::mailbox::PimMailboxListParams,
        session::PimBackend,
    };
    use io_smtp::pim::SmtpPimConfig;

    use crate::{
        app::{App, AppVocab, AppWithBuffers, SessionStreams},
        client::{
            Client,
            script::{Script, Step, answer},
        },
        error::host_failure,
    };

    /// An endpoint of each mail binding opens its session and serves its
    /// verbs over the bridge's vocabulary, which both the `App` and the
    /// `App` over a session's buffers run: a request the catalogue lacks
    /// fails to compile here.
    #[test]
    fn the_mail_endpoints_run_on_the_catalogue() {
        fn runs<R: Run<Vocab = AppVocab>>() {}

        fn reads<C: PimBackend>()
        where
            PimEndpoint<C>: PimEndpointSession<AppVocab>
                + PimEndpointMailboxList<AppVocab>
                + PimEndpointEnvelopeList<AppVocab>
                + PimEndpointMessageGet<AppVocab>
                + PimEndpointMessageAdd<AppVocab>
                + PimEndpointMessageCopy<AppVocab>
                + PimEndpointMessageMove<AppVocab>
                + PimEndpointFlagWrite<AppVocab>,
        {
        }

        fn submits<C: PimBackend>()
        where
            PimEndpoint<C>: PimEndpointSession<AppVocab> + PimEndpointSubmit<AppVocab>,
        {
        }

        runs::<App<'_>>();
        runs::<AppWithBuffers<'_, '_>>();

        reads::<ImapPimConfig>();
        reads::<JmapPimConfig>();
        reads::<GmailPimConfig>();
        reads::<MsgraphPimConfig>();

        submits::<SmtpPimConfig>();
        submits::<JmapPimConfig>();
        submits::<GmailPimConfig>();
        submits::<MsgraphPimConfig>();
    }

    /// An endpoint of a server greeting its sessions signed in.
    fn endpoint() -> PimEndpoint<ImapPimConfig> {
        let transport = ImapSessionTransport::Tls {
            host: "mail.example.org".into(),
            port: 993,
        };
        let config = ImapPimConfig {
            transport,
            session: Default::default(),
            sasl: None,
            sort_fallback: None,
        };
        PimEndpoint::new(config, None)
    }

    const GREETED: &str = "* PREAUTH [CAPABILITY IMAP4rev1] in\r\n";

    const CONNECTED: &str = "<connect imaps://mail.example.org:993>";

    const LISTED: &str = "* LIST () \"/\" INBOX\r\nTAG OK done\r\n";

    /// A session opened in the `App` of one native call lists the mailboxes
    /// in the `App` of the next, by the handle it kept: one connection.
    #[test]
    fn a_session_opened_in_one_call_lists_in_the_next() {
        let script = Script::new(GREETED);
        let mut streams = SessionStreams::new(1024, 1024 * 1024);
        let mut endpoint = endpoint();
        let mut memo = PimMemo::new();

        Client::new(script.clone())
            .session_app(&mut streams, |app| {
                app.run(|io| endpoint.open(io, &mut memo))
            })
            .unwrap();
        script.then([answer(LISTED)]);
        let params = PimMailboxListParams {
            counts: false,
            aliases: &[],
        };
        let listed = Client::new(script.clone())
            .session_app(&mut streams, |app| {
                app.run(|io| endpoint.mailbox_list(io, &mut memo, &params))
            })
            .unwrap();

        assert_eq!(listed.mailboxes.len(), 1);
        assert_eq!(script.seen(), [CONNECTED, "TAG LIST \"\" \"*\""]);
    }

    /// The transport would open a dropped connection again without a word:
    /// the handle kept on it is refused every byte, and the endpoint, whose
    /// session is lost, greets a new one.
    #[test]
    fn a_handle_whose_connection_dropped_opens_no_other() {
        for drop in [Step::Fail, Step::End] {
            let script = Script::new(GREETED);
            let mut streams = SessionStreams::new(1024, 1024 * 1024);
            let mut endpoint = endpoint();
            let mut memo = PimMemo::new();
            let mut client = Client::new(script.clone());
            client
                .session_app(&mut streams, |app| {
                    app.run(|io| endpoint.open(io, &mut memo))
                })
                .unwrap();
            let session = endpoint.session_mut().unwrap();
            let handle = session.handle;
            script.then([drop]);
            client
                .session_app(&mut streams, |app| app.imap_noop(session))
                .unwrap_err();
            assert!(session.is_lost());
            script.seen();

            let mut client = Client::new(script.clone());
            let written = client.session_app(&mut streams, |app| {
                app.run(|io| async move { io.write(handle, &[b"A LIST"]).await })
            });
            let gone = host_failure(&written.unwrap_err()).unwrap().to_string();
            assert_eq!(
                gone,
                "The connection to imaps://mail.example.org:993 is gone"
            );
            let noop = client.session_app(&mut streams, |app| app.imap_noop(session));
            assert!(matches!(noop, Err(ImapClientError::ConnectionLost)));
            assert!(script.seen().is_empty(), "nothing opened, nothing written");

            client
                .session_app(&mut streams, |app| {
                    app.run(|io| endpoint.open(io, &mut memo))
                })
                .unwrap();
            assert_eq!(script.seen(), [CONNECTED]);
        }
    }
}
