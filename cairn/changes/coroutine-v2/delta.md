---
cairn: delta
change: coroutine-v2
---

Folds into cairn/spec/offline-store.md and cairn/spec/network-trust.md. The first ADDED requirement belongs to cairn/spec/offline-store.md, beside "A pass opens its connections once" and "A mail session outlives the call that opened it"; the second ADDED requirement and the MODIFIED one belong to cairn/spec/network-trust.md.

Written for the target proposal.md recommends: the Java transport and the transport policy of rust/src/client/throttle.rs unchanged. So cairn/spec/mail.md does not move: "An HTTP sync rides out throttling", "Gmail is paced below its quota", "A dead connection is dropped, never read again" and "Submission speaks STARTTLS" keep their text. If question 2 of the proposal is ruled the other way (io-http's `HttpLayer` in this round), "A dead connection is dropped, never read again" becomes a MODIFIED requirement here (a PUT or a DELETE lost on a reused connection is not sent again) and "A credential never leaves unencrypted" another (the transport's own check). The second ADDED requirement depends on question 5.

## ADDED Requirements

### Requirement: The bridge is an io-free host whose network is the app's
The bridge SHALL run the coroutines of the family's protocol libraries (io-imap, io-smtp, io-http, io-webdav, io-jmap, io-msgraph, io-gmail, io-gcal, io-gpeople, io-gtasks, io-oauth, io-pim-discovery) on io-free's pump, and SHALL answer every network request they ask by an upcall to the app's transport, which owns every socket and every TLS session and verifies them against the platform's trust store. The library SHALL link no socket, TLS or proxy code and no blocking client of a family crate. An HTTP exchange a coroutine asks SHALL be answered by the bridge over that transport under the rules of mail ("An HTTP sync rides out throttling", "Gmail is paced below its quota", "A dead connection is dropped, never read again"), onboarding's discovery and OAuth exchanges excepted, which are sent once as they are; a redirect a coroutine asks about SHALL be decided by "Redirects are bounded and keep the credential home". A failure of the transport SHALL reach the coroutine as a failed network request and the caller with the transport's own message. The bridge SHALL keep no state of a coroutine between two native calls but a mail session's. The offline engine and the search index SHALL keep io-pimdir's own coroutines, answered through the store's driver.

#### Scenario: A book listed
- GIVEN a CardDAV account
- WHEN a pass lists a book
- THEN every byte of the REPORT leaves through the transport's connection to that origin, and the library opened no socket

#### Scenario: A certificate the phone does not trust
- GIVEN a server whose certificate the platform refuses
- WHEN any backend connects to it
- THEN the platform's handshake fails, the coroutine receives a failed network request, and the reply names the handshake failure

#### Scenario: A process killed during a pass
- GIVEN a pass half way through its requests
- WHEN the system kills the process
- THEN nothing of the bridge needs recovering at the next start: the store, the tokens and the pending grant are the app's

#### Scenario: The engine's yields
- GIVEN an offline sync
- WHEN the engine yields a load, then a push
- THEN the store's driver answers both as before, and no io-free pump is involved

### Requirement: A TLS session verifies its name and offers no application protocol
The transport SHALL verify the certificate against the name a TLS session asks, at connect and at a STARTTLS upgrade alike, and SHALL offer no application protocol through ALPN, whatever the session asks. A server that requires ALPN SHALL fail at its handshake.

#### Scenario: An HTTPS origin
- GIVEN an HTTP exchange to `https://dav.example.org`
- WHEN its connection opens
- THEN the certificate is checked against `dav.example.org`, and the handshake names no protocol

## MODIFIED Requirements

### Requirement: Redirects are bounded and keep the credential home
An HTTP request carrying a credential SHALL follow at most five redirects, SHALL NOT follow one from https to anything else, and SHALL NOT carry its credential to another origin: a WebDAV discovery or a JMAP session request SHALL fail there, and a JMAP blob download SHALL follow it without its `Authorization` header. Only a 301, 302, 303, 307 or 308 whose `Location` resolves SHALL count as a redirect, any other 3xx failing with its status. A request whose method is not safe (a JMAP upload, any write) SHALL NOT be sent to a redirect's target, on its own origin either.

#### Scenario: A download served from a CDN
- GIVEN a JMAP download URL answering 302 to `https://cdn.example.net/…`
- WHEN the blob is downloaded
- THEN the CDN is asked without the token, and the blob is read

#### Scenario: A redirect to plain http
- GIVEN a DAV server answering 301 to `http://…`
- WHEN the request follows
- THEN it fails before anything is sent there

#### Scenario: A server redirecting to itself
- GIVEN a server answering every request with a redirect
- WHEN the request follows
- THEN it fails after five redirects

#### Scenario: An upload redirected
- GIVEN a JMAP upload URL answering 307 to another path of its own origin
- WHEN a message is uploaded
- THEN the upload fails with the redirect, and nothing is sent to the target

#### Scenario: A 300 carrying a location
- GIVEN a server answering 300 with a `Location`
- WHEN any request reads it
- THEN the request fails with status 300, and nothing follows

## REMOVED Requirements

None. The migration replaces how the bridge runs its coroutines, and no requirement of cairn/spec/ describes the hand-written pumps it removes.
