---
cairn: log
change: the-rest-of-the-family-follows
date: 2026-12-14
---

# On the split core

The app's part of io-free's change the-rest-of-the-family-follows (io-free cairn/changes/the-rest-of-the-family-follows), after Himalaya's on the-core-knows-no-request: io-free names no request any more, the requests live in one crate per domain (io-net, io-random, io-time, ...) and the hosts in one crate per domain and runtime (io-random-std, ...). io-free-hosts leaves the manifest. Nothing a user sees changes, and no line changes under android/.

## What landed

- rust/Cargo.toml: io-free-hosts out; io-net (the requests the bridge's net module answers) and io-random-std (the random module) in, io-random as a dev-dependency for the tests' random module. Every family crate of the graph is pinned by git in `[patch.crates-io]`: io-free and the domains (io-net, io-random, io-time) and io-random-std on master, the protocol libraries on coroutine-v2. rust/Cargo.lock is relocked on those pushed revisions, no path source: io-net, io-random, io-random-std and io-time in, io-free-hosts out (and an unused io-socks patch entry an earlier local night left), no other package moved.
- rust/src/app.rs: the catalogue names `random: crate::app::random`, io-random-std itself, and in the tests rust/src/app/random.rs, which draws IMAP tags `A1`, `A2` and so on (counted per test thread) and any other bytes 0, 1, 2 and so on, as io-imap's scripted random module does, so a test writes the same client bytes on every run.
- io-imap's `tag` module is gone (io-imap a1ae38f, as Himalaya's d2631aa6): the catalogue loses its `tag` line and rust/src/mail/imap.rs the tag count a session kept across calls. Each command draws its tag from the random module, `A` and the decimal of 8 random octets where it was `A1`, `A2` and so on per connection. Only the server sees a tag.
- rust/src/client/net.rs, a host module like io-net-std's: io-net's `NetSlot` and `net_group`, `NetUrlOpen` failing through io-free's `Fallible` (with `NetError`) where it implemented `NetFallible`, a read answered through io-net's `NetAnswer::filled`. A close no longer forgets the stream's read buffer by hand: the pump does it as it hands the close out. An open still does, as a stream opened again on an origin takes its handle back.
- Imports: `io_free::net::*` became `io_net::*` (`NET_WRITE_CHUNK` for `io::WRITE_CHUNK`), `Handle` comes from `io_free::buffer`, and the stream requests a coroutine of the bridge asks itself (`io.close` in rust/src/client/http.rs, `io.tls_upgrade` in rust/src/mail/smtp.rs) go through io-net's `NetAsk`.
- The rust/src/lib.rs and rust/src/app.rs headers name the new crates.

## Checks

- Reference: a `git archive` of 8f86cedb built on the pre-split sources of the family (io-free 6888fc1, io-free-hosts 94a82b2, io-http 8cb932f, io-oauth 1579703, io-smtp 52c2269, io-jmap 1332337, io-msgraph e20068a, io-gmail c8310a5, io-webdav, io-gcal and io-gpeople at their pre-split heads), io-imap 9707a37 (the last revision with the tag module), io-gtasks c0cf94c and io-pim-discovery b486adb.
- `cargo test`: 772 passed and 1 ignored on both sides, the same 773 names and outcomes. `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` clean. `cargo deny check`: bans, licenses and sources ok, advisories failing on the yanked serde, serde_core and serde_derive 1.0.229, as on the reference. `cargo doc --document-private-items` under `-D warnings` fails on the same five pre-existing lints as the reference (mail/jmap.rs, search/coverage.rs, search/find.rs, calendar/edit.rs twice). `cargo tree -i io-free-hosts` finds nothing.
- `gradle -p android :app:testDebugUnitTest :client:testDebugUnitTest`: 1,098 JVM tests, 1,095 passed and 3 skipped, on both sides, the same names and outcomes. ThrottleStopTest `anInterruptCutsAThrottledWaitShort` failed once on the reference, under the load of a parallel Rust build (an `InterruptedException` at its `stopper.join()`), and passed on its run again.
- Release libpimalaya.so against the reference: arm64-v8a 12,494,560 to 12,474,912 bytes (-0.16 %), armeabi-v7a 8,915,160 to 8,895,328 (-0.22 %), x86_64 14,362,064 to 14,326,560 (-0.25 %), x86 14,442,764 to 14,397,628 (-0.31 %).
- No line changed under android/. Nothing ran on a device or against a real account.

Capabilities moved: none.
