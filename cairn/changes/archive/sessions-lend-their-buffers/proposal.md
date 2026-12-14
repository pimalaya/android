---
cairn: change
id: sessions-lend-their-buffers
status: landed
created: 2026-12-14
---

# Sessions lend their read buffers to each call's catalogue

## Why

An IMAP or SMTP session spans several runs, each on an `App` built for one native call (`Client::app`, the net module borrowing the call's transport), while its stream and read buffers live on. `ImapSession::on_app` and `SmtpSession::on_app` moved the session's buffers into the `App` and back, a `ReadBuffers::new(0, 0)` placeholder left in the session meanwhile. A panic unwinding between the two moves left the placeholder in the IMAP session Java holds and io-free's out-of-step mark with the dropped `App`. 55f62594 worked around it: `on_app` set the session's `out_of_step` flag for as long as a command ran, so an unwinding command left it set and the next verb reopened.

io-free's change buffers-outlive-the-app (owner's go of 2026-12-14, option M) adds `App::with_buffers(&mut buffers)`: an `AppWithBuffers` runs the `App`'s modules over buffers the caller keeps, implementing `Run`, so the session lends its buffers and nothing moves. Android is its reference binding, adopted in the same change.

## What

1. `ImapSession::on_app` and `SmtpSession::on_app` run each command over `app.with_buffers(buffers)`, the session's buffers borrowed: no `mem::replace`, no placeholder. The command closures take `&mut AppWithBuffers<'_, '_>`, so a session's command never reaches the `App`'s own buffers.
2. The IMAP session reopens on io-free's mark: before a command (`ImapSession::signed`, `ImapSession::attempt`), `ImapState::stale` reads `out_of_step || buffers.out_of_step(commands.handle)`. The flag of 55f62594 goes; `out_of_step` keeps marking what it marked before, an answer left part unread and a failed wire.
3. The handle is stable across calls: each call's `App` builds a fresh net module (`NetStreams`, its stream table empty), and `on_app` opens the session's URL on it before the command, so the session's stream is always the first one, `Handle(0)`, the handle `ImapState::new` starts from.

Nothing else in rust/src moves buffers in or out of an `App`: account/discovery.rs and client/http.rs size the buffers of an `App` living one run, and the discovery layer's buffers are the layer's own, for one run.

No behaviour a user sees changes: no CHANGELOG entry.
