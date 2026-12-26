---
cairn: spec
capability: network-trust
status: current
---

# Network trust

Where a credential may go. A password or token leaves only over TLS, follows a redirect only to the server it belongs to, follows a server-named href only within that server's site, and a rotating refresh token is spent once. The rules are enforced where the bytes leave, in the bridge and again in the transport, so no forgotten call site can bypass them.

### Requirement: A credential never leaves unencrypted
The app SHALL send a password or token only over TLS: `https`, `imaps`, `smtps`, or `smtp` after a completed STARTTLS. The bridge SHALL refuse to write an HTTP `Authorization` header over plain http, an IMAP `AUTHENTICATE` or `LOGIN` over plain imap and an SMTP `AUTH` before STARTTLS, and the transport SHALL refuse the same on any socket that is not TLS. An `imap://` account SHALL be refused before its greeting is read, the bridge speaking no IMAP STARTTLS.

#### Scenario: A plain server reaches the bridge
- GIVEN an account whose endpoint is `http://dav.example.org/` or `imap://mail.example.org:143`
- WHEN it signs in
- THEN nothing carrying the credential is written, and the failure names the server without the credential

### Requirement: A Basic login holding a colon is refused
The bridge SHALL refuse to build an HTTP Basic credential whose login holds a colon, before any request: RFC 7617 section 2 ends the user-id at the first colon, so the server would read another user.

#### Scenario: A login with a colon
- GIVEN a CardDAV account whose login is `jane:work`
- WHEN it signs in
- THEN nothing is sent, and the failure says the username holds a colon

### Requirement: Redirects are bounded and keep the credential home
An HTTP request carrying a credential SHALL follow at most five redirects, SHALL NOT follow one from https to anything else, and SHALL NOT carry its credential to another origin: a WebDAV request or a JMAP session or upload request SHALL fail there, and a JMAP blob download SHALL follow it without its `Authorization` header.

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

### Requirement: A server's answer is read up to a bound
An HTTP answer the bridge reads whole (a JSON reply, a multistatus, a card, an event or a message) SHALL be refused once its body passes the HTTP library's bound, 256 MiB (io-http `HTTP_DEFAULT_MAX_BODY_LEN`), the call failing and nothing past the bound held.

#### Scenario: A server answering without end
- GIVEN a CardDAV server answering a REPORT with a body of 1 GiB
- WHEN the book syncs
- THEN the read stops at 256 MiB and the pass fails on that book, the app's memory never holding the rest

### Requirement: A read asks for what the read buffer holds
The bridge SHALL ask the transport for at most the free space of the stream's read buffer, 16 KiB at most per upcall, and SHALL copy the bytes once into it. An HTTP answer the bridge read whole to tell whether it is throttled SHALL be handed over in as many reads as it needs, the bytes past the free space carried by the stream, served before the transport is read again and dropped when the stream is closed or opened again; such an answer SHALL NOT fail for outgrowing the read buffer when its reader consumes it as it comes.

#### Scenario: A large refusal read whole
- GIVEN a 403 answer with a 200 KiB body, read through a read buffer of 64 KiB at most
- WHEN its reader consumes the bytes as they come
- THEN the answer is read to its end, no octet lost and the read buffer never full

### Requirement: A read waits on the transport's deadlines alone
The transport SHALL give up connecting after 10 s and reading after 30 s of silence, and the bridge SHALL refuse a read asking a deadline of its own, a zero one included, without reading the transport, the refusal being io-net's `NetTimeoutRefused`. A coroutine that then reads without a deadline (the closing of an IMAP or an SMTP session) SHALL wait under the transport's own. A coroutine needing a bounded or a zero-timeout read (IMAP IDLE, a push channel, a peek at bytes not yet sent) SHALL NOT be run on Android until the transport offers one.

#### Scenario: A coroutine asks for a read deadline
- GIVEN a coroutine reading with a timeout of its own
- WHEN the bridge serves the read
- THEN the read fails at once with `NetTimeoutRefused` and the transport is not read

#### Scenario: A session closed
- GIVEN an SMTP session whose message the server took
- WHEN it is closed
- THEN `QUIT` is written and its reply read under the transport's deadline, and a connection lost meanwhile leaves the message sent

### Requirement: A server-named href stays on the server
A principal or home set a DAV server names SHALL be used only on the origin that named it, or over https on a sibling host under the same site, a generic second level (`co.uk`) being no site.

#### Scenario: iCloud's calendar home
- GIVEN `caldav.icloud.com` naming its calendar home on `p42-caldav.icloud.com`
- WHEN calendars are listed
- THEN the home set is used
- AND one named on another site is refused

### Requirement: An OAuth credential is renewed once at a time
Renewing an OAuth credential SHALL hold that credential's process-wide lock and read the stored credential first: when another caller renewed it meanwhile, that renewal SHALL be reused rather than spending the retired refresh token, and a renewal SHALL be written onto the stored account, never onto a caller's stale copy.

#### Scenario: Three mail workers find the token expired
- GIVEN three sync workers holding the same account with refresh token R0
- WHEN each answers 401 and renews
- THEN one token request is made, and all three continue with its tokens
