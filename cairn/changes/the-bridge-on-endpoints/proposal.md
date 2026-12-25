---
cairn: change
id: the-bridge-on-endpoints
status: active
created: 2026-12-25
---

# The bridge on endpoints

## Why

Himalaya, Cardamum, Calendula and Carillon open, keep, reopen and close their network sessions through io-pim's endpoints (`PimEndpoint` over a `PimBackend`). The bridge still does it by hand: rust/src/mail/imap.rs reopens its connection itself, rust/src/mail/smtp.rs signs in its own way, and every HTTP backend goes through a layer of its own (rust/src/client/http.rs). The plan is the Android section of the io-pim change `the-family-on-endpoints` (nine steps, written 2026-12-20). This change checks it against the code of 2026-12-25 and corrects it.

Behaviour is reproduced, bugs included: suspected bugs are listed below and fixed in none of these steps.

## What is out of date in the plan of 2026-12-20

- Step 1 was not source-compatible: io-smtp's `SmtpSession` gained a public `capabilities` field.
- Step 2 cannot serve ALPN: Java's `Transport` offers none. It is refused, and an Android endpoint is configured with an empty `alpn`, which is what the bridge sends today.
- Step 3 asks for one sentence in io-pim's spec. That sentence is still missing, and it is not enough: the bridge also loses its handle table between two calls (see below).
- Step 4 deletes less than announced. The sync verbs stay on the same IMAP connection until step 6, so `ImapState` keeps the selected mailbox, its cache and the run's files; only the opening, the sign-in and the reopening leave.
- Step 4 on SMTP and step 5 lose facts the app relies on: no binding keeps the error it failed with (`PimError::originated` has no caller in io-imap, io-smtp, io-gmail, io-msgraph and io-jmap), and a move answers a count, not the new UID.
- Step 5 cannot move Gmail, Graph and JMAP before R7: an endpoint's requests go through io-http's layer, which has no pacing yet.
- Step 7 is half unblocked: the CardDAV, CalDAV, People, Google Calendar, JMAP and Graph bindings now exist for contacts and calendars. Tasks still have no io-pim domain, and io-gtasks no `pim` feature.
- The watch decided on 2026-12-24 does not concern the phone, which keeps no IDLE.

## One app per native call, one host per pass

**Answer: io-pim's code allows it, its documentation forbids it, and the bridge as it stands breaks it.**

What allows it:

- `PimEndpoint` holds a configuration, a secret, the binding's session and a mark, never an app (io-pim src/endpoint.rs, lines 103 to 111). Each of its methods receives `io: Io<V>` (line 163 for the opening), and `Io` is an empty token (io-free src/io.rs, line 20).
- io-free documents this very case: "A module borrowing a resource for one call only forces an `App` per call while the streams outlive it", the session keeping the read buffers (io-free src/app.rs, from line 199).

What forbids it, in words only: "a session runs only on the app that opened it" (io-pim src/client.rs, lines 11 and 12) and "the sessions living in the app that opened them" (io-pim cairn/spec/session.md, line 42).

What breaks it: a session stores a number, its `Handle` (io-imap src/client.rs, line 97), and the bridge gives that number a meaning in a table built empty with each `App` (`Streams::default()` in rust/src/client/net.rs, line 502). In the next call the lookup fails (line 346).

Tried on 2026-12-25 in a scratch copy of the crate, with a scripted transport: an IMAP endpoint opened in one `App`, then two mailbox lists, each in an `App` of its own.

| Handle table | First list | Second list | Connections |
|---|---|---|---|
| Rebuilt with each `App` (today) | fails, "No stream open as 0" | works, after a new sign-in | 2 |
| Kept beside the endpoint | works | works | 1 |

So three things live a pass beside the endpoint: the read buffers, the handle table and Java's `Transport`. The monotonic clock must also count from one origin across calls, which step 2 did.

## The steps

Line counts are those of 2026-12-25, before this change, tests in the file included.

### 1. Relock (done)

Eleven family crates moved to the head of their branch in rust/Cargo.lock, no other dependency. One line of rust/src/mail/smtp.rs (792 lines) follows io-smtp's new field.

### 2. The catalogue (done)

- Time: rust/src/app/time.rs. The clocks are the system's, a sleep goes to Java through `Host::sleep`, and a wait the app stops interrupts the coroutine.
- Process: rust/src/app/process.rs refuses every command, so a command secret fails under the code `secret`.
- Net: rust/src/client/net.rs (680 lines) opens `NetEndpoint::Tls` through Java. The scheme follows the port (993 `imaps`, 465 `smtps`, else `https`), so the connection has the key the account's URL gives on standard ports.
- Trust: rust/src/client/trust.rs (278 lines). A plain TCP stream names no protocol, so it is now held to the credential rules of HTTP, IMAP and SMTP together. Without it, the endpoint path would escape the network-trust spec.
- Proof: a test in rust/src/app.rs compiles the IMAP, SMTP, JMAP, Gmail and Graph mail endpoints against the bridge's vocabulary. io-pim is a dev-dependency until step 4 uses it.

What Java cannot serve:

| Asked | Answer |
|---|---|
| ALPN | refused before connecting |
| A TLS or proxy profile other than the default | refused before connecting |
| A Unix socket | refused |
| A second TLS connection to an origin already open | refused: Java holds one connection per origin |
| A read with its own deadline, zero included | refused, as today: Java's 30 seconds alone apply |
| A connection made at once | made at the first byte, so a connect failure shows at the first read or write |

Java's own cleartext guard (`Transport.cleartextCredential`) knows `http`, `imap` and `smtp` but not `tcp`: on a `tcp` URL only the bridge's guard applies. No call of the app opens such a stream with a credential before step 4.

### 3. A session outlives its app

- Touches: rust/src/client/net.rs, rust/src/app.rs, rust/src/mail/session.rs (1,353 lines); in io-pim, the two sentences quoted above.
- Does: keeps the handle table and the read buffers together in one value the mail session owns, lent to each call's `App`.
- Deletes: nothing.
- Risk: low. A handle kept after Java dropped its connection would let Java reconnect silently, without a sign-in.
- Check: the scratch experiment above becomes a unit test driven by hand, and it fails against today's code.

Done 2026-12-25 (`SessionStreams`, rust/src/app.rs). Java drops a connection by itself only when a read or a write fails or a read finds its end, and the bridge sees each of these: the stream is then gone, and refuses every byte until the next connection request. `Transport.close` drops all of them unseen, but Java frees the session's handle with it (`MailSession.release`).

### 4. IMAP and SMTP sessions on endpoints

- Touches: rust/src/mail/imap.rs (2,212 lines) and its relocate.rs and floor.rs, rust/src/mail/smtp.rs, rust/src/mail/session.rs, rust/src/ffi/mail.rs (995 lines).
- IMAP: `PimEndpoint<ImapPimConfig>` opens, signs in, reopens and closes. The sync verbs keep running their own commands on the connection through `PimEndpoint::session_mut`, which io-pim provides for that. `ENABLE QRESYNC` and the selected mailbox are redone each time the endpoint opened a new session.
- SMTP: waits for io-smtp. The outbox must know whether a message was refused for good or may have left, and the binding answers a text (io-smtp src/pim.rs, lines 229 to 233 and 292 to 308).
- Deletes: `ImapSession::connect`, `reopen` and the stale mark, then `SmtpSession::connect`; about 200 lines, not the whole files.
- HTTP mail sessions stay as they are.
- Risk: medium. The endpoint codes only a real refusal as `secret` where the bridge says 401 for any failed sign-in (suspected bug 1).
- Check: the sequence of commands on the wire compared before and after, by hand-driven tests; then the e2e suite on IMAP targets, run by the owner.

Done 2026-12-25. What the code proved otherwise:

- No extra sign-in after a failed verb: an endpoint closes its session after a failed capability, and the verbs of this step run on `session_mut`, which it does not watch. A verb the server refused keeps its connection, as before; one left out of step is closed and opened again, as before. Ruling 1 applies from step 5.
- SMTP does not submit through the binding's `submit`: it reads the envelope off the headers, where the app states its own, blind copies included and `Bcc` already taken out. The message goes by `smtp_message_send` on `session_mut`, so the bridge reads io-smtp's typed error directly. The origin io-smtp now keeps serves the applications that submit through the endpoint, and the bridge once it does.
- io-imap and io-smtp keep no origin on a failed opening, so neither the transport's own message nor "the sign-in had begun" can be read from the endpoint's error. The net module notes both while a session opens (`Opening`, rust/src/client/net.rs).

The wire, before and after. The commands of every session that opens are the same, IMAP and SMTP. What differs:

| Case | Before | After |
|---|---|---|
| IMAP or SMTP sign-in refused, greeting refused | the connection stays until the next verb, or takes an SMTP `QUIT` | closed at once, nothing more written |
| SMTP sign-in cut by the network | a second connection opened in silence, `QUIT` written on it ungreeted | nothing more |
| SMTP message taken, or credential checked | `QUIT`, the dead connection kept in Java's pool | `QUIT`, then closed |
| Second SMTP message on one transport | the connection of the first read again, the send failed, the message left for the next drain (suspected bug 3) | a session of its own |
| IMAP greeting `PREAUTH` | `AUTHENTICATE`, which the server answers `BAD` | no sign-in |
| Token whose URL names no user | refused after the greeting (and an SMTP `EHLO`) | refused before connecting |
| SMTP URL under a scheme in clear (`http`, `imap`) | connected in clear, `AUTH` written: the guard reads each scheme for its own protocol's credential | refused before connecting |
| Key of the connection in Java | the account's URL | `tcp` for STARTTLS, `https` for TLS on another port than 993 and 465 |

### 5. The verbs with a counterpart

| Verb | On an endpoint |
|---|---|
| Mailbox list | possible on IMAP |
| Flag write | possible on IMAP, but it refuses a keyword the mailbox cannot keep, where the bridge sends it |
| Move | blocked: the app needs the new UID (`COPYUID`), `PimMessagesDone` holds a count |
| Copy | possible on IMAP; the binding searches the UIDs first, the app looks for a copy already made: to compare |
| Append | possible on IMAP; same comparison, the app never appending twice |
| Remove for good, detach from one mailbox | to compare, the app's rules being its own |
| Submit | as SMTP in step 4 |
| Read | the bridge writes bodies to files, the capability returns them in memory |
| Any verb on Gmail, Graph and JMAP | blocked on the pacing (R7) |

- Touches: rust/src/mail/session.rs, and the verbs of rust/src/mail/imap.rs; later rust/src/mail/gmail.rs (1,183 lines), jmap.rs (1,075) and msgraph.rs (1,374).
- Deletes: one hand-written verb per row moved.
- Risk: medium on IMAP; high on the HTTP backends, whose pacing was tuned on real accounts.
- Check: one verb at a time, its commands compared before and after.

### 6. The sync verbs (blocked)

Waits for the sync design of the family, which is not settled: nothing is designed here. It is the step that would remove rust/src/client/http.rs (410 lines) and rust/src/client/throttle.rs (1,861 lines), and it also waits for R7.

### 7. Contacts, calendars and tasks

- Touches: rust/src/contact/ (carddav.rs 306 lines, gpeople.rs 1,170, jmap.rs 1,236, msgraph.rs 1,013), rust/src/calendar/ (caldav.rs 549, gcal.rs 1,020, jmap.rs 514, msgraph.rs 887) and rust/src/client/webdav.rs (535).
- Contacts and calendars: the eight endpoints compile against the bridge's vocabulary (tried in the scratch copy). Their verbs wait for R7, being HTTP, and their listings for step 6.
- Tasks (gtasks.rs 569 lines, todo.rs 453, task.rs 853): blocked, no io-pim domain.
- Risk: high for the same reason as step 5. Check: as step 5.

### 8. The store stays Java's

No change: platform SQLite, no store lock (owner decision of 2026-11-13), the engine's driver in rust/src/offline.rs until R8.

### 9. Gate

The bridge's checks, the JVM unit tests and the e2e suite. Nothing on a device or a real account without the owner's grant. The branch stays coroutine-v2 until the libraries are released.

## What the libraries owe

| Repository | Where | What | Needed by |
|---|---|---|---|
| io-pim | src/client.rs lines 11 and 12, cairn/spec/session.md line 42 | a session is bound to the host's state (streams, buffers), not to one app value | step 3 |
| io-smtp | src/pim.rs | keep the send error as the origin (`PimError::originated`); done 2026-12-25 | step 5, submit |
| io-imap, io-smtp | `session_open` in src/pim.rs | keep the opening error as the origin, so the bridge tells the phase and the transport's failure without noting them itself | after step 4 |
| io-imap, io-pim | `PimMessagesDone` in io-pim src/mail/message.rs line 314 | the new ids of a move | step 5 |
| io-http and the HTTP bindings | io-http src/layer.rs line 117 | a `probe` field in each configuration: the bridge refuses the zero-timeout read, so each reuse of a kept connection would open a new one | step 5, HTTP |
| io-http | its layer | the pacing as a request (R7) | steps 5 to 7, HTTP |

## Suspected bugs, not fixed

1. A sign-in that fails for any reason, a lost connection included, is reported as status 401 on IMAP (rust/src/mail/imap.rs, lines 501 and 520) and SMTP (rust/src/mail/smtp.rs, line 167). Java then renews a token or asks for the password when the network failed.
2. Java reconnects on any read or write to an origin it holds no connection for (`Transport.connect`), so a command sent on a dropped connection reaches a server that has not greeted yet. Since step 3 the bridge refuses it on a session's stream; HTTP and DNS over a URL still rely on it.
3. After an accepted message, the SMTP connection stayed in Java's pool past its `QUIT`, so the next message of the same drain read its end instead of a greeting and waited for the next drain. Gone with step 4, the endpoint closing the stream it opened.
4. A submission URL under `http` or `imap` sent its credential in clear: both guards read a scheme for its own protocol's credential alone, and the SMTP session checked no scheme (shown on the scripted transport, against the spec of network-trust.md). Gone with step 4, which refuses such a URL before connecting; the guards themselves still read each scheme alone.

## Questions for the owner

Answered on 2026-12-25: 1 IMAP first, then SMTP once io-smtp keeps its error; 2 reproduced, not fixed; 3 accepted; 4 yes, in step 4, with a unit test. 5 and 6 are open.

1. **Does IMAP move alone in step 4, with SMTP waiting for io-smtp and HTTP for R7?** Recommended: yes. Moving SMTP now would lose "refused for good" and "may have been sent", so a message could be sent twice.
2. **Does a failed sign-in keep saying 401 when the network failed?** Recommended: reproduce it in step 4 from the endpoint's error, then fix it on its own.
3. **Is one more sign-in after a failed IMAP verb accepted?** The endpoint closes its session after every failure. Recommended: yes, it is the family's rule and failures are rare; to watch with servers limiting connections.
4. **Should Java's cleartext guard also cover `tcp`?** Recommended: yes, in step 4, before a STARTTLS session uses it: the spec asks both sides to refuse.
5. **Is one connection per origin still enough?** Recommended: yes for mail sessions, which use one. To ask again for the HTTP endpoints.
6. **Do tasks get an io-pim domain?** Android alone needs it. Recommended: decide after step 6; the present code works until then.
