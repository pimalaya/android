---
cairn: delta
change: the-bridge-on-endpoints
---

Folds into cairn/spec/network-trust.md, but for two requirements that fold into cairn/spec/mail.md: "A mail session opens and closes as one" and "An IMAP session out of step is opened again". It covers steps 1 to 4; steps 5 to 7 add theirs when they are written.

## ADDED Requirements

### Requirement: A stream the transport cannot serve is refused
The bridge SHALL refuse, before any byte is sent, a connection asking for an application protocol (ALPN), for a TLS or proxy profile other than the default, for a Unix socket, or for a second TLS connection to an origin already open. The failure SHALL say what is not served.

#### Scenario: A session asking for ALPN
- GIVEN a session configured to offer `imap` through ALPN
- WHEN it connects
- THEN the connection is refused with the reason, and nothing is sent

#### Scenario: A second session on one server
- GIVEN a TLS stream open to `mail.example.org:993`
- WHEN another session connects to the same origin
- THEN it is refused, and the first stream is untouched

### Requirement: The bridge runs no command
The bridge SHALL refuse every command a session asks to run, a secret read from a command included.

#### Scenario: A command secret
- GIVEN an endpoint whose secret is a command
- WHEN its session opens
- THEN the opening fails under the code `secret`, saying that Android runs no command, and nothing is sent

### Requirement: A connection that dropped is not opened again in silence
A stream a session opened by a connection request SHALL hold that one connection. Once it failed, ended or was closed, the bridge SHALL refuse to read or write on the stream until a session connects again, without asking the transport, which would open another connection to a server that greeted nobody. A session SHALL keep its streams across native calls: the connection it opened in one call serves the next.

#### Scenario: Two calls on one session
- GIVEN an IMAP session opened by one native call
- WHEN the next call lists the mailboxes
- THEN the list goes out on the same connection, with no other sign-in

#### Scenario: A connection dropped under a session
- GIVEN an IMAP session whose connection ended under its last command
- WHEN a command is written on the handle it kept
- THEN it is refused and no connection opens, until the session signs in again

### Requirement: A mail session opens and closes as one
An IMAP or SMTP session that fails to open SHALL leave no connection behind, and SHALL write nothing past the failure. A failure from the first byte of its sign-in on SHALL answer status 401, a network failure included, and one before it no status; it SHALL carry the transport's own message when the transport failed. An SMTP session SHALL end with `QUIT`, unless its connection is lost, and drop its connection, after a message taken as after one refused, so each message meets a greeting of its own. An account whose URL is not one TLS protects, or that signs in with a token and names no user, SHALL be refused before any connection. A server greeting an IMAP session `PREAUTH` SHALL NOT be asked to sign it in.

#### Scenario: A password refused at submission
- GIVEN an SMTP server answering `AUTH` 535
- WHEN a message is submitted
- THEN the submission fails with status 401, the connection is dropped, and the message waits

#### Scenario: Two messages in one drain
- GIVEN two queued messages of one account
- WHEN the outbox drains
- THEN each goes in a session of its own, greeted, signed in and closed

## MODIFIED Requirements

### Requirement: A credential never leaves unencrypted
The app SHALL send a password or token only over TLS: `https`, `imaps`, `smtps`, or `smtp` after a completed STARTTLS. The bridge SHALL refuse to write an HTTP `Authorization` header over plain http, an IMAP `AUTHENTICATE` or `LOGIN` over plain imap and an SMTP `AUTH` before STARTTLS, and the transport SHALL refuse the same on any socket that is not TLS. A plain TCP stream opened by host and port names no protocol: the bridge and the transport SHALL refuse all of these on it until it is upgraded to TLS. An `imap://` account SHALL be refused before its greeting is read, the bridge speaking no IMAP STARTTLS.

#### Scenario: A plain server reaches the bridge
- GIVEN an account whose endpoint is `http://dav.example.org/` or `imap://mail.example.org:143`
- WHEN it signs in
- THEN nothing carrying the credential is written, and the failure names the server without the credential

#### Scenario: A plain TCP stream
- GIVEN a stream opened to `mail.example.org:587` and not upgraded
- WHEN a session writes `AUTH PLAIN` on it
- THEN the write is refused, and the credential does not leave

### Requirement: An IMAP session out of step is opened again
A batched body `FETCH` that fails with part of its answer left unread on the connection (a body announced past its bound, a FETCH line naming no UID, a line past its bound, an answer ending before its tagged status, `BYE`) SHALL close the connection, no `LOGOUT` written on it, and open it again, greeted, signed in, QRESYNC enabled and the mailbox opened again, before any other command is written on it, so no command reads another's lines; the batch SHALL then be read one message after another, as a batch refused with `NO` or `BAD` is. A server whose batched FETCH line names no UID SHALL have every later batch of the session read one message after another. Every other IMAP command (LIST, SEARCH, SORT, a header or size FETCH, EXAMINE, SELECT, ENABLE, STORE, COPY, MOVE, EXPUNGE, APPEND) that fails with its answer part unread (a line no client can decode, a response past its bound, an end of stream or `BYE` before its tagged status, the connection failing under it) SHALL leave the session out of step, and the next command SHALL open the connection again, greeted and signed in, before it is written; a command answered `NO` or `BAD`, or `OK` with nothing named, leaves it in step. A session that cannot sign in again at once SHALL open again before its next verb.

#### Scenario: A LIST left part unread
- GIVEN an IMAP server answering a LIST with a line no client can decode before its mailboxes
- WHEN the roster is listed, then listed again
- THEN the first listing fails and the second lists each mailbox once, on a connection opened again

#### Scenario: A STORE whose connection died
- GIVEN an IMAP connection dying before a `UID STORE` is answered
- WHEN the marker is written again
- THEN it is written on a connection opened again and signed in, where it went out on a new connection nobody signed in on

#### Scenario: A body announced past its bound
- GIVEN an IMAP server answering a batch of three bodies with the second announced at 10 MB over a 65 KB bound, the rest of the answer following
- WHEN the bodies are read, then read again
- THEN both reads hand the three bodies whole, the connection opened again once

## REMOVED Requirements

None.
