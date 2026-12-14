---
cairn: log
date: 2026-12-14
change: sessions-lend-their-buffers
---

# Sessions lend their read buffers to each call's catalogue

The owner's go of 2026-12-14 on io-free's change buffers-outlive-the-app (option M, `App::with_buffers`), Android adopting it in the same change as its reference binding. io-free is path-patched in an untracked rust/.cargo/config.toml until it is pushed, so rust/Cargo.lock records io-free as a path source for now.

## What landed

- rust/src/mail/imap.rs: `ImapSession::on_app` runs each command over `app.with_buffers(buffers)`, the session's read buffers borrowed: the two `mem::replace` and the `ReadBuffers::new(0, 0)` placeholder are gone, and so is the flag 55f62594 set while a command ran. `run`, `attempt`, `write` and `on_app` take closures on `&mut AppWithBuffers<'_, '_>`, so a command never reaches the `App`'s own buffers. `ImapState::stale` (`out_of_step || buffers.out_of_step(commands.handle)`) decides the reopen in `signed` and `attempt`; `out_of_step` keeps marking an answer left part unread and a failed wire.
- rust/src/mail/smtp.rs: `SmtpSession::on_app` the same, no reconnect logic, the session living one native call.
- rust/src/app.rs: the module doc says a session runs each call's `App` over its buffers.
- rust/src/mail/imap/tests.rs: the regression test's doc says where the mark now lives.

The handle is stable across calls: each call's `App` builds a fresh net module (`NetStreams`, an empty stream table), and `on_app` opens the session's URL on it first, so the session's stream is always `Handle(0)`, as `ImapState::new` starts. The mutation below shows it: the next call's LIST was refused for the mark the previous call left, so it ran on the same handle.

Nothing else in rust/src moves buffers in or out of an `App`: account/discovery.rs and client/http.rs size the buffers of an `App` living one run, and the discovery layer's buffers live one run.

## Checks

- `a_command_a_panic_cut_off_opens_the_connection_again` passes. With `stale` reduced to `out_of_step` (the mark ignored), it fails: left `(Err("IMAP LIST failed: IMAP command failed: Network request failed: Stream out of step after a run dropped mid-command"), 0)`, right `(Ok(["INBOX", "Archive"]), 1)`; reverted.
- `cargo test` (rust/): 777 passed and 1 ignored, as on 55f62594. `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` clean; `cargo deny check`: advisories, bans, licenses and sources ok.
- `gradle -p android :app:testDebugUnitTest :client:testDebugUnitTest`: 1,099 JVM tests (1,084 and 15), 3 skipped, none failed, as before.
- Release libpimalaya.so against 55f62594 (both built by `cargo ndk build --release --locked` from the same target directory, the gradle build's own the same size): arm64-v8a 12,481,712 to 12,473,552 bytes (-0.07 %), armeabi-v7a 8,899,296 to 8,892,832 (-0.07 %), x86_64 14,339,104 to 14,369,472 (+0.21 %), x86 14,401,276 to 14,386,652 (-0.10 %).
- cairn/verify.sh: conformant. Nothing ran on a device or against a real account.

Capabilities moved: mail ("A dead connection is dropped, never read again" modified: a session keeps its read buffers and lends them to each call's catalogue). No CHANGELOG entry: nothing a user sees moves.
