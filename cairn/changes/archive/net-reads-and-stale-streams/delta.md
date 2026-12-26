---
cairn: delta
change: net-reads-and-stale-streams
---

The two ADDED requirements belong to cairn/spec/network-trust.md, after "A server's answer is read up to a bound"; the MODIFIED one is cairn/spec/mail.md's.

## ADDED Requirements

### Requirement: A read asks for what the read buffer holds
The bridge SHALL ask the transport for at most the free space of the stream's read buffer, 16 KiB at most per upcall, and SHALL copy the bytes once into it. An HTTP answer the bridge read whole to tell whether it is throttled SHALL be handed over in as many reads as it needs, the bytes past the free space carried by the stream, served before the transport is read again and dropped when the stream is closed or opened again; such an answer SHALL NOT fail for outgrowing the read buffer when its reader consumes it as it comes.

#### Scenario: A large refusal read whole
- GIVEN a 403 answer with a 200 KiB body, read through a read buffer of 64 KiB at most
- WHEN its reader consumes the bytes as they come
- THEN the answer is read to its end, no octet lost and the read buffer never full

### Requirement: A read waits on the transport's deadlines alone
The transport SHALL give up connecting after 10 s and reading after 30 s of silence, and the bridge SHALL refuse a read asking a deadline of its own, a zero one included, without reading the transport. A coroutine needing a bounded or a zero-timeout read (IMAP IDLE, a push channel, a peek at bytes not yet sent) SHALL NOT be run on Android until the transport offers one.

#### Scenario: A coroutine asks for a read deadline
- GIVEN a coroutine reading with a timeout of its own
- WHEN the bridge serves the read
- THEN the read fails at once and the transport is not read

## MODIFIED Requirements

### Requirement: A dead connection is dropped, never read again
The transport SHALL drop an origin's connection on any read or write failure, a read timeout included, and at the end of its stream, and the bridge SHALL tell it to on any transport error, on every backend. Before a new HTTP request on a held connection, the connection SHALL be dropped unless the last answer on it was read to its end by its framing (`Content-Length` or chunked) and did not say `Connection: close`, so no answer, late or cut short, is ever read as another request's. A stream a run left out of step, stopped before its reply came, SHALL have its connection dropped before its origin is opened again, whatever the protocol. A chunk size that is not bare hex digits, or names more than 64 MiB, SHALL count as framing that cannot be told: the answer passes through untouched and its connection is not reused. A reused connection that ends or fails before the first byte of an answer to an idempotent request (GET, HEAD, OPTIONS, PROPFIND, REPORT, PUT, DELETE) SHALL be reopened and the request sent again once (RFC 9112 section 9.3.1); a read that timed out SHALL NOT, the server being perhaps still at work on it, and any other request SHALL fail. A verb on a held session that fails after its connection was lost SHALL be run once more on a reopened session, an IMAP one greeted and authenticated again; a verb a live server refuses SHALL NOT be run again.

#### Scenario: A run stopped before its reply
- GIVEN a run that wrote a request and stopped before reading its reply
- WHEN the next run opens the same origin and sends its own request
- THEN it goes on a new connection, and the late reply is never read as its own

## REMOVED Requirements

None.
