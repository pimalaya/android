---
cairn: log
change: a-refused-deadline-has-a-name
date: 2026-12-26
---

# A refused deadline has a name

The closings of io-imap and io-smtp ask a deadline since the audit before the merge, which the bridge refuses: `QUIT` and `LOGOUT` went out and the connection was dropped on the answer. The bridge now refuses with io-net's `NetTimeoutRefused`, which the closings recognise: they read once more, under the transport's 30 s, as they did before.

A read taking its deadline from the coroutine, down to the Java socket, remains the lasting answer, and what IDLE and a push channel wait for.

Capabilities moved: network-trust.
