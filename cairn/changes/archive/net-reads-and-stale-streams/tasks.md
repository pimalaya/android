---
cairn: tasks
change: net-reads-and-stale-streams
---

# Tasks

Gate: in rust/, `cargo clippy --all-targets -- -D warnings`, `cargo test`, `cargo deny check`, `cargo fmt --check`; `gradle -p android :app:testDebugUnitTest :client:testDebugUnitTest`; release libpimalaya.so per ABI against bd528350, under 5 % growth. No git write, no device, no live account.

- [x] Baseline on bd528350: Rust test names and outcomes, release library sizes (check: written in the log). 772 passed and 1 ignored; JVM 1,098 from the run of 2026-12-14 on the same android/ tree
- [x] Regression tests written first and run on bd528350's code (check: each failure quoted in the log): the out-of-step reopen, a whole answer past the read limit; the carry-over dropped on reopen and an in-step reopen kept as guards
- [x] 1. Pull-model reads: `Host::read(url, into)`, `Client::read`, `Client::http_read` answering `StreamRead`, the net module's carry-over, the JNI host's one array and `get_region`, Transport.java's `read(String, byte[], int)`, consumer-rules.pro, every test fake (check: the gate; no expectation changed)
- [x] 2. Out-of-step reset on open, by URL and by `NetConnect` (check: the regression test green, red again with the reset disabled)
- [x] 3. Read-deadline requirement in cairn/spec/network-trust.md (check: folded)
- [x] Fold the delta, CHANGELOG, log cairn/log/2026-12-14-net-reads-and-stale-streams.md, change archived as landed
