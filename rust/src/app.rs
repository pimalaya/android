//! # Catalogue
//!
//! The bridge's one catalogue, declared with io-free's `app!`: the Java
//! transport as its net module ([`net`]), io-imap's tags, the IMAP body
//! sink ([`body`]), and io-free-hosts' random module, which draws the
//! SCRAM client nonce io-imap and io-smtp ask for from the operating
//! system's secure source. Every coroutine of the bridge runs on an
//! [`App`], with `app.run` or a library's extension trait.
//!
//! An `App` lives for one run on a native call's [`Client`], built by
//! [`Client::app`] from the client itself, the only thing its net module
//! is configured with. A session spanning calls keeps its read buffers and
//! tags and hands them to the `App` of each call.
//!
//! [`net`]: crate::client::net
//! [`body`]: crate::mail::imap::body

use crate::client::{Client, Host, net::Wire};

io_free::app! {
    net: crate::client::net;
    tag: io_imap::tag;
    body: crate::mail::imap::body;
    random: io_free_hosts::random;
}

impl<H: Host> Client<H> {
    /// Runs `f` on a catalogue whose net module is this client.
    pub fn app<T>(&mut self, f: impl FnOnce(&mut App<'_>) -> T) -> T {
        let wire = Wire::new(self);
        let mut app = App::new(&wire);
        f(&mut app)
    }
}
