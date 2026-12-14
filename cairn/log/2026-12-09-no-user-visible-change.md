---
cairn: log
change: no-user-visible-change
date: 2026-12-09
---

# The catalogue draws the SCRAM nonce

Follow-up of 2026-12-09-the-app-catalogue on io-free 84df986 and io-free-hosts fe5300a, under the owner's ruling that the catalogue is internal machinery (io-free cairn/changes/the-app-catalogue, journal "Owner rulings after the run").

- io-imap and io-smtp now draw the SCRAM client nonce themselves when none is given, so their session vocabularies ask io-free's `RandomBytes` and `ImapRun` and `SmtpRun` need a random module in the catalogue: without one the bridge no longer compiled. rust/src/app.rs adds `random: io_free_hosts::random`, io-free-hosts taken with its `random` feature alone (getrandom, already in the tree through rand, and io-free; no net, no TLS), pinned on its `master` branch like io-free. The bridge enables no `scram` feature, so no mechanism asks for it today and nothing a user sees changes.
- Kept by ruling: a Basic user-id holding a colon is refused (RFC 7617 section 2).
- Test: `the_catalogue_draws_random_bytes` (rust/src/client/net.rs). 771 passed and 1 ignored before (the port), 772 and 1 after; clippy `--all-targets --all-features -D warnings`, `cargo doc` and `cargo ndk -t arm64-v8a check` green, built against the local io-* libraries through path patches. Gradle and the device not run.

Capabilities moved: none.
