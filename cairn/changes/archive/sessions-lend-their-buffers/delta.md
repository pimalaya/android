---
cairn: delta
change: sessions-lend-their-buffers
---

The MODIFIED requirement is cairn/spec/mail.md's: its last sentence gains the session's buffers, lent and never moved. Its scenarios stand.

## ADDED Requirements

## MODIFIED Requirements

### Requirement: A dead connection is dropped, never read again
The transport SHALL drop an origin's connection on any read or write failure, a read timeout included, and at the end of its stream, and the bridge SHALL tell it to on any transport error, on every backend. Before a new HTTP request on a held connection, the connection SHALL be dropped unless the last answer on it was read to its end by its framing (`Content-Length` or chunked) and did not say `Connection: close`, so no answer, late or cut short, is ever read as another request's. A stream a run left out of step, stopped before its reply came, SHALL have its connection dropped before its origin is opened again, whatever the protocol. A chunk size that is not bare hex digits, or names more than 64 MiB, SHALL count as framing that cannot be told: the answer passes through untouched and its connection is not reused. A reused connection that ends or fails before the first byte of an answer to an idempotent request (GET, HEAD, OPTIONS, PROPFIND, REPORT, PUT, DELETE) SHALL be reopened and the request sent again once (RFC 9112 section 9.3.1); a read that timed out SHALL NOT, the server being perhaps still at work on it, and any other request SHALL fail. A verb on a held session that fails after its connection was lost SHALL be run once more on a reopened session, an IMAP one greeted and authenticated again; a verb a live server refuses SHALL NOT be run again. An IMAP session whose command an internal failure cut off (a panic caught at the native call) SHALL open its connection again, greeted and authenticated, before its next verb, its read buffers built anew. A session spanning native calls SHALL keep its read buffers and lend them to each call's catalogue (io-free's `App::with_buffers`), never moving them, so the out-of-step mark io-free sets on a command cut off stays with the session, where its next verb reads it.

## REMOVED Requirements
