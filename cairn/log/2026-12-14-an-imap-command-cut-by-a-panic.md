---
cairn: log
date: 2026-12-14
change: an-imap-command-cut-by-a-panic
---

# An IMAP command cut by a panic

A panic inside an IMAP command unwound through `ImapSession::on_app` past the line handing the read buffers back, and the native call caught it. The session Java holds kept the `ReadBuffers::new(0, 0)` placeholder with `out_of_step` false, while the command's answer stayed on the pooled connection: the next verb failed with "Read buffer full at 1 bytes", and only the one after it opened the connection again.

`on_app` now marks the connection out of step while the command runs and puts the previous mark back when it returns, so an unwinding command leaves the mark set and the next verb goes through `reopen` (transport reset, greeting, sign-in, a new `ImapState` and its buffers). SMTP needs nothing: its session lives within one native call and is dropped with it.

Regression test `a_command_a_panic_cut_off_opens_the_connection_again` (rust/src/mail/imap/tests.rs, `Scripted::panics_after`): it failed before the fix with the buffer-full error and no reset, and passes after. Suite 777 passed, 1 ignored.

Capabilities moved: mail ("A dead connection is dropped, never read again", one sentence and the scenario "An IMAP command cut off by a panic").
