---
cairn: tasks
change: sessions-lend-their-buffers
---

# Tasks

Gate: in rust/, `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo deny check`; `gradle -p android :app:testDebugUnitTest :client:testDebugUnitTest`; release libpimalaya.so per ABI against 55f62594, under 5 % growth. io-free path-patched in an untracked rust/.cargo/config.toml until its change buffers-outlive-the-app is pushed. No git write, no device, no live account.

- [x] Baseline on 55f62594: 777 passed and 1 ignored in rust/; release libraries per ABI built by `cargo ndk build --release --locked` (check: written in the log)
- [x] 1. `ImapSession::on_app` and `SmtpSession::on_app` over `app.with_buffers(buffers)`, closures on `&mut AppWithBuffers<'_, '_>`, no `mem::replace`, no placeholder (check: the gate)
- [x] 2. `ImapState::stale` (`out_of_step` or io-free's mark on `commands.handle`) before each command in `signed` and `attempt`, the flag of 55f62594 gone (check: `a_command_a_panic_cut_off_opens_the_connection_again` green, red with the mark left out of `stale`)
- [x] 3. Handle stability across calls (check: written in the proposal and the log)
- [x] Nothing else in rust/src moves buffers in or out of an `App` (check: grep of `mem::replace` and `app.buffers`)
- [x] Fold the delta into cairn/spec/mail.md, log cairn/log/2026-12-14-sessions-lend-their-buffers.md, change archived as landed; no CHANGELOG entry, nothing a user sees moving
