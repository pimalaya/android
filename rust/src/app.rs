//! # Catalogue
//!
//! The bridge's one catalogue, declared with io-free's `app!`: the Java
//! transport as its net module ([`net`]), the IMAP body sink ([`body`]),
//! and io-random-std as its random module, which draws the tag of each
//! IMAP command and the SCRAM client nonce io-imap and io-smtp ask for
//! from the operating system's secure source. Every coroutine of the
//! bridge runs on an [`App`], with `app.run` or a library's extension
//! trait.
//!
//! An `App` lives for one run on a native call's [`Client`], built by
//! [`Client::app`] from the client itself, the only thing its net module
//! is configured with. A session spanning calls keeps its read buffers and
//! runs the `App` of each call over them ([`App::with_buffers`]), so a
//! command cut off marks them where the session's next command looks.
//!
//! [`net`]: crate::client::net
//! [`body`]: crate::mail::imap::body

use crate::client::{Client, Host, net::Wire};

io_free::app! {
    net: crate::client::net;
    body: crate::mail::imap::body;
    random: crate::app::random;
}

/// The random module: io-random-std's, a counting one in the tests.
#[cfg(not(test))]
pub use io_random_std as random;

#[cfg(test)]
pub mod random;

impl<H: Host> Client<H> {
    /// Runs `f` on a catalogue whose net module is this client.
    pub fn app<T>(&mut self, f: impl FnOnce(&mut App<'_>) -> T) -> T {
        let wire = Wire::new(self);
        let mut app = App::new(&wire);
        f(&mut app)
    }
}
