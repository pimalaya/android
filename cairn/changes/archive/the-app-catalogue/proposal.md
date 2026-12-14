---
cairn: change
id: the-app-catalogue
status: landed
created: 2026-12-09
---

# The bridge on io-free's app catalogue

## Why

io-free's change the-app-catalogue (io-free cairn/changes/the-app-catalogue) was born from the redundancy of the Android and Linux ports: every application hand-wrote its pump loops and the match routing each request to a host, at every entry point. The protocol libraries now ship extension traits (`ImapRun`, `ImapBodyRun`, `SmtpRun`) run on a catalogue an application declares once with `app!`, and modules a catalogue names (io-imap's tags, its body slot). The bridge had five hand-written pumps (net answers, HTTP, discovery, IMAP, SMTP) and a vocabulary of its own for IMAP.

## What

- One `app!` (rust/src/app.rs): `net` the bridge's own module over the Java transport (rust/src/client/net.rs), `tag` io-imap's tag module, `body` io-imap's body module over the bridge's files (rust/src/mail/imap/body.rs). `Client::app` builds one `App` per run from the native call's client, its only configuration.
- The net module serves io-free's `Net` group plus a request of the bridge's own, `NetUrlOpen`: the Java transport keys its connections by URL, whose scheme (`http`, `imap`, `smtp`, `tcp`) the credential checks read, which no `NetConnect` endpoint carries. A `NetConnect` to a TCP endpoint opens a resolver's `tcp://` stream as before; the other requests the transport cannot serve are refused.
- IMAP runs through `ImapRun` and `ImapBodyRun` (the silent STORE and the SASL commands through `app.run`), its read buffers, tag count and session carried by the state that outlives a call; SMTP through `SmtpRun` (the SASL commands through `app.run`), STARTTLS as the net module's TLS upgrade.
- io-http gives its exchange no slot of a catalogue, and the bridge keeps its own HTTP exchange (throttling, settle and resend rules tied to the Java transport, its redirect policy): a coroutine over io-http's `Http`, and discovery's over io-pim-discovery's `Discovery`, run inside a layer coroutine of the bridge's own on the `App`, each exchange opened by `NetUrlOpen`. The libraries' HTTP extension traits (`MsgraphRun`, `GcalRun`, `DiscoveryRun` and the others) stay unused: they answer through io-http's `HttpLayer`, whose connections, resends and redirects would duplicate or bypass the transport's.
- io-http now refuses a Basic login holding a colon (RFC 7617 section 2), so `Auth::authorization` is fallible.
