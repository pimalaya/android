---
cairn: log
change: the-app-catalogue
date: 2026-12-09
---

# The bridge on io-free's app catalogue

Phase 6 of io-free's the-app-catalogue (io-free cairn/changes/the-app-catalogue): the bridge declares one catalogue and runs every coroutine on it, its hand-written pumps on the network gone.

- rust/src/app.rs: `app!` with `net: crate::client::net`, `tag: io_imap::tag`, `body: crate::mail::imap::body`. `Client::app` builds one `App` per run from the native call's client (the `Wire` view the net module is built from), so no host is built by hand; a session keeps its read buffers and tags across calls and lends them to each run.
- rust/src/client/net.rs: the net module (`NetStreams`, slot `io_free::slot::Net`) over the transport, one handle per origin as the transport keeps one connection per origin (a pump tracks at most 8 streams a run, `RUN_STREAMS`, and a run walking a server's URLs one handle each failed with `NetTooManyStreams`), a throttled stream through `Client::http_write` and `Client::http_read`. It serves io-free's `Net` group and `NetUrlOpen`, a request of the bridge's own: the Java transport keys its connections by URL, whose scheme the credential checks read. `Client::answer` and the free `fill` and `put_back` helpers are gone into it.
- rust/src/client/http.rs: `http_layer` runs a coroutine over io-http's `Http` on the `App`, each exchange (`http_send`) opening its stream by `NetUrlOpen` and running io-http's HTTP/1.1 send on the catalogue; the redirect decision moved onto `HttpRedirectState::decide`. io-http defines no slot for `HttpSend`, so this layer stays the bridge's: the libraries' HTTP extension traits answer through `HttpLayer`, whose connection reuse, resends and redirects would duplicate the transport's throttling and the bridge's redirect policy.
- rust/src/account/discovery.rs: `discovery_layer`, the same for io-pim-discovery's `Discovery`, its network requests forwarded to the net module (`Forward`), the resolver's TCP stream opened by `NetConnect`.
- rust/src/mail/imap.rs and rust/src/mail/imap/body.rs: commands through `ImapRun` and `ImapBodyRun` on io-imap's `ImapSession`, the silent STORE and the SASL commands through `app.run`; streamed bodies through io-imap's body module over `BodyFiles`; the `BridgeImap` vocabulary and its pump gone. Tags are io-imap's (`A1`, `A2`) where the bridge numbered `P1`, `P2`. One `ImapClientError` replaces the per-command errors io-imap no longer has; what a failure left unread and which `NO` refuses a write read the same.
- rust/src/mail/smtp.rs: commands through `SmtpRun`, the SASL commands through `app.run`, STARTTLS as the net module's TLS upgrade. Whether a message was handed over reads the last octets the client wrote (`Client::written`), as the pump's tap did.
- rust/src/client.rs: `Auth::authorization` is fallible, io-http refusing a Basic login holding a colon (RFC 7617 section 2); `Auth::bearer` for a token.
- Tests: the net module's tests run on the `App`; `a_run_walking_many_urls_of_one_server_goes_through` added (fails with a handle per URL). 771 passed, 1 ignored (770 before). clippy with `-D warnings` clean; `cargo ndk -t arm64-v8a check` green. Built against the local io-* libraries through path patches; rust/Cargo.lock to be relocked once they are pushed. Gradle and the device not run.

Capabilities moved: network-trust (requirement "A Basic login holding a colon is refused" added).
