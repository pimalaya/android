---
cairn: change
id: net-reads-and-stale-streams
status: landed
created: 2026-12-14
---

# Net reads that fit, and no stale stream reused

## Why

Three points the owner gave a go on 2026-12-14, left by the coroutine-v2 port (cairn/changes/coroutine-v2, its risk 8 and question 2).

1. Reads are pushed, where io-net pulls. Java hands whatever chunk it has (`Transport.read`, up to 16 KiB, or a whole throttled HTTP answer from `Client::http_read`, up to 256 KiB of body past a 64 KiB head), the bridge copies the JNI array into a `Vec`, then into the pump's spare in a loop (`fill` in rust/src/client/net.rs), growing the read buffer and failing the read once a chunk outgrows the buffer's limit, whatever the coroutine consumes. Four copies per byte (socket to Java's buffer, to a fresh array, to a `Vec`, to the spare) where two do.
2. A reused handle may read a dead connection. The net module keeps one handle per origin and forgets its read buffer on every open (`answer.buffers().remove(handle)`), which also clears io-free's out-of-step mark (io-free src/buffer.rs, `HostBuffers::remove`), while Java keeps the pooled connection. A run stopped before its reply marks the stream out of step; the next open on that origin clears the mark and the next request reads the late reply as its own, against cairn/spec/mail.md "A dead connection is dropped, never read again".
3. The read deadline is the transport's alone. The net module refuses a read asking a timeout of its own (`NetReadParams.timeout`), a zero one included, and Java's deadlines (10 s connect, 30 s read) stand. No spec line says so, so a coroutine needing a bounded or zero-timeout read (IMAP IDLE, a push channel, a peek) looks portable to Android when it is not.

## What

1. The native side asks the transport for at most the spare's length, capped at 16 KiB per upcall: `Host::read(url, into)` fills `into` and answers how many bytes came, the JNI host passing one Java array per native call to `Transport.read(String, byte[], int)`, which calls `InputStream.read(into, 0, max)`, and copying the bytes once into the spare (`JByteArray::get_region`). `Client::http_read` still hands back the first bytes of an answer whole where it reads them to tell a throttled one; the net module copies what fits into the spare and keeps the rest in a per-handle carry-over, served first by the next read of that handle and dropped when the handle is closed or opened again. No io-free change.
2. On every open by URL or by `NetConnect`, a handle whose stream is out of step has its transport connection reset (`Host::reset`, the path `NetClose` takes) before the handle is reused, then its read buffer, mark and carry-over are forgotten as before. A stream in step keeps its connection.
3. A network-trust requirement says a read waits on the transport's deadlines alone and that a coroutine needing its own read deadline cannot run on Android. No code change.

Out of scope: the IMAP and SMTP sessions open their handle without a request (`NetStreams::open`), keeping their read buffers across calls with their marks, so a pump refuses their requests until the session reconnects: unchanged.

## Evidence

- Point 2 reproduced before the fix: `a_stream_left_out_of_step_is_reset_before_it_opens_again` (rust/src/client/net.rs) read `reply to first` where `reply to second` was due, with no reset. In production no path drops a pump while its `App` lives (every run is pumped to completion, and a panic is caught at the JNI boundary with the `App` and its buffers dropped), so the hole is latent, reachable once a run is cut short on purpose (a timeout, an early return) as io-free documents.
- Point 1: `a_whole_answer_past_the_read_limit_is_read_through` failed with `BufferFull(ReadBufferFull(65536))` before the change, a 200 KiB 403 body through a 64 KiB buffer (risk 8 of coroutine-v2).

## Risks

- JNI signature change of `Transport.read`: a stale R8 keep rule strips the method in release builds. android/client/consumer-rules.pro moves with it; `assembleRelease` is part of the gate.
- Every test fake of `Host` hands at most what it is asked; a fake handing more would hide a split answer, so each one copies its scripted chunk piecewise.
