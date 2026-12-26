//! # Pimalaya Android
//!
//! The Rust half of Pimalaya Android, loaded by the app's `:client` module
//! as libpimalaya.so: every protocol, document format and sync decision,
//! driven over JNI by a Java side that owns the sockets and the store.
//!
//! ## Boundary
//!
//! Java owns everything with a platform behind it: TCP and TLS, the SQLite
//! pimdir store, the scheduler, the phone's contacts and calendars. This
//! crate performs no I/O: every byte goes out through a [`client::Host`],
//! and [`ffi`] holds the only implementation over JNI and every export.
//!
//! An export decodes its JNI strings, builds an account and the params of
//! one operation, calls it, and encodes the reply as JSON: a value, or
//! `{"error", "status"?}` ([`error::BridgeError`]), whose HTTP status is
//! what Java branches on (401 renews a token, 412 retries, 404 converges).
//!
//! ## Layout
//!
//! The three domains are [`contact`], [`calendar`] and [`mail`]. Each owns
//! its types, a router ([`contact::Contacts`], [`calendar::Calendars`],
//! [`mail::session::Mail`]) dispatching an operation on the account's
//! backend, and one file per backend named after the io- crate it drives.
//!
//! Five modules cut across them. [`account`] tells backends apart and
//! holds onboarding (discovery, OAuth); [`client`] the transport policy
//! (throttling, trust) and the protocol plumbing several domains share;
//! [`app`] the catalogue every coroutine runs on; [`offline`] the
//! io-pimdir engine; [`ffi`] the JNI surface.
//!
//! ## Backends
//!
//! An account is a base URL: a CardDAV or CalDAV context root, or a
//! sentinel scheme (`msgraph://`, `jmap://`, `google://`) standing for an
//! API with no root to name, opaque to Java ([`account::Backend`]).
//!
//! A backend is a struct holding the client and the credential every verb
//! needs (`Webdav`, `Msgraph`, `Jmap`, `Gpeople`, `Gcal`, `Gmail`). One
//! serving several domains lives in [`client`], and each domain adds its
//! verbs in its own file; IMAP and SMTP are sessions in [`mail`].
//!
//! ## Calls and sessions
//!
//! A native call builds a [`client::Client`], runs one operation and drops
//! it; the transport pools the sockets underneath. Mail keeps a session
//! across calls instead ([`mail::session`]), handed to Java as a handle,
//! holding the protocol state an IMAP conversation needs.
//!
//! ## Coroutines
//!
//! Every protocol crate is an io-free one, run on the bridge's catalogue
//! ([`app`]): a net module over the [`client::Host`] answering io-net's
//! requests, whose network is Java's (`client::net`), a time module whose
//! waits are Java's too, a process module refusing every command, an IMAP
//! body sink and io-random-std's random module. IMAP and SMTP run through
//! their crates' extension traits; a coroutine over io-http's exchange runs
//! inside a layer of the bridge's own (`client::http`, the discovery's in
//! `account`), io-http giving that exchange no slot: every byte through
//! the throttling of `client::throttle`, a redirect decided by
//! `client::trust`. A failure crosses as its chain of causes
//! ([`error::chain`]).
//!
//! ## Offline engine
//!
//! The `offline*` exports run io-pimdir's sync engine through
//! [`offline::Driver`]: every yield goes to the Java `OfflineDriver` as
//! one JSON envelope ([`offline::wire`]), storage yields served by the
//! store and remote ones by the domain exports above.
//!
//! ## JSON contract
//!
//! Replies keep the bytes Java always saw. Those once built with `json!`
//! came out in alphabetical key order (serde_json sorts its maps), so their
//! typed successors declare fields in that order, the one Java compares
//! printed models in; types typed from the start keep their own.
//!
//! A typed input models what the Java producer sends, and nothing more.
//!
//! ## Tests
//!
//! Two levels (GUIDELINES tests-002). Unit tests live in src/, in the tests
//! module closing a file or its sibling tests.rs, and touch no network:
//! they test the file's pure decisions, and drive a coroutine by hand, the
//! server's bytes in and the bytes it writes out, which is how a failure
//! path is covered. No test stands a host or a server in for the Java
//! transport. The integration level is the app's e2e suite, which runs
//! this library over JNI against the test accounts; the JVM unit tests
//! load it too.

// NOTE: a cdylib whose every module is private; its docs are read with
// `cargo doc --document-private-items`, where these links resolve.
#![allow(rustdoc::private_intra_doc_links)]

mod account;
mod app;
mod calendar;
mod client;
mod contact;
mod error;
mod ffi;
mod logger;
mod mail;
mod offline;
mod search;
