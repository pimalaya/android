---
cairn: log
change: net-reads-and-stale-streams
date: 2026-12-14
---

# Net reads that fit, and no stale stream reused

The owner's go of 2026-12-14 on three points the coroutine-v2 port left (cairn/changes/coroutine-v2, risk 8 and question 2): reads in io-net's pull model, a stream left out of step reset before its origin opens again, and the read-deadline limit written down. No io-free change.

## What landed

- rust/src/client.rs: `Host::read(url, into)` reads at most `into`'s length and answers how many octets came, zero at the end; `Client::read` the same, resetting the connection on failure as before. `READ_CHUNK` (16 KiB), the most one read asks, and `StreamRead`, what one read handed: `Into(n)`, or `Whole(bytes)` for the first octets of an HTTP answer.
- rust/src/client/throttle.rs: `Client::http_read(url, into)` reads a followed answer straight into `into` (`StreamRead::Into`) and still hands the first octets of an answer whole (`StreamRead::Whole`), read 16 KiB at a time onto one buffer (`read_onto`) to tell a throttled one. The throttling, the settle and the resend rules do not move.
- rust/src/client/net.rs: a read asks the transport for at most the spare of the stream's read buffer and records the octets with `filled`, the `fill` loop gone. A stream carries what a whole answer left past the spare (`Opened::carry`), served before the transport is read again and dropped on close and on open. An open by URL or by `NetConnect` (`NetStreams::reopen`) resets the transport's connection first when io-free marks the stream out of step, then forgets its read buffer, mark and carry. A read asking a deadline is refused before the spare is taken, as before.
- rust/src/ffi/host.rs: the JNI read passes one Java array per native call (16 KiB, made at the first read) and the most it may fill, `Transport.read(String, byte[], int)`, and copies the octets once into the spare with `JByteArray::get_region`, where it copied a fresh array into a `Vec` and the `Vec` into the spare.
- android/client/src/main/java/org/pimalaya/client/Transport.java: `int read(String url, byte[] into, int max)` reads with `InputStream.read(into, 0, max)`, 0 at the end of the stream, refusing a `max` below 1; the 16 KiB buffer field and the copy into a fresh array are gone. android/client/consumer-rules.pro keeps the new signature.
- rust/src/client/http.rs: the doc of `READ_BUFFER_LIMIT` no longer says it must hold a whole answer.
- Test fakes (rust/src/client/fake.rs, client/trust/tests.rs, client/throttle.rs, client/net.rs, mail/imap/tests.rs, mail/smtp.rs, account/discovery.rs, offline.rs): each hands at most what it is asked, a scripted chunk split over as many reads as it takes (`hand`, `hand_queue`, `hand_front` in fake.rs). The throttle tests read through `http_read_next`, a 16 KiB buffer as the net module's. No expectation changed.

## The stale stream, reproduced

`a_stream_left_out_of_step_is_reset_before_it_opens_again` runs, on one `App`, a coroutine that opens the stream by URL, writes `first` and panics before its reply (caught in the test, so the pump is dropped mid-run and marks the stream out of step, as io-free documents for a timeout or an early return), then a second run opening the same URL, writing `second` and reading a line. On bd528350's code it read `reply to first`, the late reply, with no reset of the transport; it reads `reply to second` with one reset now. With the reset disabled and point 1 kept, it fails the same way again.

In production no path drops a pump while its `App` lives: every run is pumped to completion, and a panic is caught at the JNI boundary with the `App` and its read buffers dropped. The hole is latent; the test guards it for the first run cut short on purpose. The IMAP and SMTP sessions open their stream without a request (`NetStreams::open`) and keep their read buffers, marks included, across calls, so a pump refuses their requests until the session reconnects: unchanged.

## Checks

- Regression tests on bd528350's code (rust/src/client/net.rs, run before any fix): `a_stream_left_out_of_step_is_reset_before_it_opens_again` failed (left `reply to first`, right `reply to second`); `a_whole_answer_past_the_read_limit_is_read_through`, a 403 with a 200 KiB body through a read buffer of 64 KiB at most read by a coroutine consuming as it comes, failed with `BufferFull(ReadBufferFull(65536))`. `a_stream_opened_again_drops_what_it_carried` and `a_stream_in_step_opens_again_on_its_connection` passed there and stay as guards; the first fails when the carry is kept across a reopen.
- JVM: `aReadTakesAtMostWhatItAsks` (TransportTest) reads an answer one byte, then three bytes at a time on one connection, settled and reused.
- `cargo test` (rust/): 776 passed and 1 ignored, against 772 and 1 on bd528350: the same 773 names and outcomes plus the four tests above. `cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` clean. `cargo deny check`: advisories, bans, licenses and sources ok.
- `gradle -p android :app:testDebugUnitTest :client:testDebugUnitTest :app:assembleRelease`: 1,099 JVM tests, 1,096 passed and 3 skipped, against 1,098 (1,095 and 3) on the run of 2026-12-14 on the same android/ tree: the same names plus `aReadTakesAtMostWhatItAsks`. ThrottleStopTest drives the real exports over a loopback TLS server, so the new JNI read signature is exercised on the host. The release APKs build, and `apkanalyzer` finds `int read(java.lang.String,byte[],int)` kept in the arm64-v8a one.
- Release libpimalaya.so against bd528350 (both built by `cargo ndk build --release --locked` from the same target directory; the gradle build's own libraries are byte for byte the same size): arm64-v8a 12,475,952 to 12,481,136 bytes (+0.04 %), armeabi-v7a 8,896,288 to 8,898,704 (+0.03 %), x86_64 14,332,288 to 14,337,696 (+0.04 %), x86 14,394,124 to 14,399,468 (+0.04 %).
- cairn/verify.sh: conformant. Nothing ran on a device or against a real account.

Capabilities moved: network-trust ("A read asks for what the read buffer holds" and "A read waits on the transport's deadlines alone" added), mail ("A dead connection is dropped, never read again" modified: a stream left out of step is dropped before its origin opens again).
