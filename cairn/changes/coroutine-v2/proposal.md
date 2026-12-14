---
cairn: change
id: coroutine-v2
status: active
created: 2026-12-07
---

# The app onto coroutine v2: an io-free host whose network is Java's

## Why

The twelve protocol libraries the bridge drives were rewritten on io-free (their `coroutine-v2` branches), and the family plan (io-free cairn/changes/family-migration, wave 4) moves the applications onto them one at a time, this app last, "as its own round". This is the plan of that round, from a read-only survey of 2026-12-07: no build, no git write, nothing migrated. It waits for the owner's rulings (section 9).

One finding shapes everything: on Android the socket and TLS are Java's, so the bridge is already a pump with Java as its host, by bytes. The move is from twenty hand-written pumps over eleven coroutine models to four io-free pumps over the same Java transport. pimalaya-stream's hosts do not apply, and in this round the Java side does not change.

Counting: [M] measured or read on 2026-12-07, [E] estimated. "prod" is every .rs file under rust/src without its inline test modules, test-only files left out, docs and blanks included (io-imap's report method). Rust paths are relative to rust/src/, Java paths to android/. One unit is one io-imap-sized port.

## 1. Where it stands

### The boundary [M]

- Java owns TCP and TLS. client/src/main/java/org/pimalaya/client/Transport.java (409 lines) opens `java.net.Socket`, secures it with `SSLSocketFactory.getDefault()` and the platform's default hostname verifier, connects within 10 s, reads within 30 s, keeps one connection per origin keyed by URL, offers no ALPN and knows no proxy. CONTRIBUTING.md states it as design: "TLS and TCP live in Java on purpose".
- The JNI cut is the `Host` trait of client.rs (lines 75 to 112): `read`, `write`, `begin`, `settle`, `reset` and `starttls` on a URL, `serve` (one JSON request to the store's driver), `sleep`, `now`. ffi/host.rs `JniHost` (244 lines) is its only implementation outside tests, built at 58 sites of ffi/. Of the 123 natives of Native.java, 49 take a `Transport` and 3 an `OfflineDriver`.
- rust/Cargo.lock holds 168 packages and none of pimalaya-stream, io-free, io-proxy, rustls or native-tls.
- A `Transport` lives a pass (21 `new Transport()` sites). A mail session pairs one with a Rust handle (MailSession.java, mail/session.rs), so IMAP state already outlives a native call.
- The bridge asks the clock (`jiff`, `Instant`), randomness (`rand`) and files (`std::fs`, message sources and blobs) itself. No family coroutine is involved there.

### Family crates [M]

| Crate | Lock | Features | Driven in (prod lines) | How |
|---|---|---|---|---|
| io-http | 0.9.0 | `client` | 13 files name its request and auth types; client/throttle.rs (1,008) and client/trust.rs (312) hold the transport policy | no coroutine of its own driven: the API crates embed its `Http11Send` |
| io-webdav | 0.14.0 | `client` | client.rs (331), client/webdav.rs (242), contact/carddav.rs (302), calendar/caldav.rs (385) | pumps 1 to 3 |
| io-jmap | 0.11.1 | `client`, `ical`, `vcard` | client/jmap.rs (387), contact/jmap.rs (660), calendar/jmap.rs (446), mail/jmap.rs (1,017), mail/jmap_step.rs (211) | pumps 4 to 6 |
| io-msgraph | 0.11.0 | `client`, `ical`, `vcard` | client/msgraph.rs (150), contact/msgraph.rs (635), calendar/msgraph.rs (828), calendar/todo.rs (400), mail/msgraph.rs (1,185) | pump 7 |
| io-gmail | 0.10.0 | `client` | mail/gmail.rs (1,054), its pacing in client/throttle.rs | pump 8 |
| io-gcal | 0.6.0 | `client`, `ical` | calendar/gcal.rs (982) | pump 9 |
| io-gtasks | 0.3.0 | `client`, `ical` | calendar/gtasks.rs (425) | pump 10 |
| io-gpeople | 0.9.1 | `client`, `vcard` | contact/gpeople.rs (688) | pump 11 |
| io-imap | 0.12.0 | `client` | mail/imap.rs (2,184) | pumps 12 and 13 |
| io-smtp | 0.10.0 | `client` | mail/smtp.rs (399) | pumps 14 and 15 |
| io-pim-discovery | 0.15.0 | `autoconfig`, `pacc`, `rfc6764`, `rfc8414`, `rfc8620` | account/discovery.rs (425), ffi/account.rs (700) | pumps 16 and 17 |
| io-oauth | 0.8.0 | `client` | account/oauth.rs (443) | pumps 18 to 20 |
| io-pimdir | 1.0.0 | `indexer` (tests add `client`, `vendored`, `search`) | offline.rs (602), offline/, search/ | its own `PimdirCoroutine`, 2 pumps, out of this change |

No `*ClientStd` and no client trait of a family crate is named anywhere in rust/src (0 matches for `ClientStd`): every crate is pumped by hand.

### The twenty pumps [M]

| # | Where (line of the `resume`) | Drives | Becomes |
|---|---|---|---|
| 1 | client.rs:160 `Client::run` | any io-webdav coroutine yielding `WebdavYield` | the HTTP pump |
| 2 | client.rs:195 `Client::run_redirect` | `WebdavRedirectYield`: principal and home sets | the HTTP pump, the redirect decided by answering `HttpRedirectDecide` |
| 3 | client/webdav.rs:200 `run_sync_collection` | `WebdavSyncCollection`, its refusals kept typed | the HTTP pump |
| 4 | client/jmap.rs:119 `Jmap::run_redirect` | `JmapRedirectYield`: session, blob download and upload | the HTTP pump and `HttpRedirectDecide` |
| 5 | client/jmap.rs:192 `Jmap::try_run` | any `JmapYield` coroutine | the HTTP pump |
| 6 | mail/jmap.rs:379 `run_email_changes` | `JmapEmailChanges` | the HTTP pump |
| 7 | client/msgraph.rs:59 `Msgraph::try_run` | any io-msgraph coroutine | the HTTP pump |
| 8 | mail/gmail.rs:987 `Gmail::run_at` | any io-gmail coroutine, paced | the HTTP pump, pacing before the call as on master |
| 9 | calendar/gcal.rs:268 `Gcal::try_run` | any io-gcal coroutine | the HTTP pump |
| 10 | calendar/gtasks.rs:303 `Gtasks::try_run` | any io-gtasks coroutine | the HTTP pump |
| 11 | contact/gpeople.rs:484 `Gpeople::try_run` | any io-gpeople coroutine | the HTTP pump |
| 12 | mail/imap.rs:371 `ImapSession::attempt` | any io-imap coroutine, with its `Fragmentizer` and tag | the IMAP pump |
| 13 | mail/imap.rs:1302 `stream_batch` | `ImapMessageFetchStreamBatch`, bodies written to files | the IMAP pump, answering the body requests |
| 14 | mail/smtp.rs:70 `SmtpSession::run` | any io-smtp coroutine | the SMTP pump |
| 15 | mail/smtp.rs:165 `submit` | `SmtpMessageSend`, sniffing the final dot | the SMTP pump |
| 16 | account/discovery.rs:354 `run_discovery` | any `DiscoveryYield` coroutine | the discovery pump |
| 17 | account/discovery.rs:380 `run_mechanism` | the same, a transport failure resumed as an end of stream | the discovery pump |
| 18 to 20 | account/oauth.rs:303, 352, 391 | `Oauth20ClientRegister`, `Oauth20AccessTokenRequest`, `Oauth20AccessTokenRefresh` | the HTTP pump, unthrottled as on master |

Two more pumps drive io-pimdir (offline.rs:305 `Driver::drive`, search/refresh.rs:89) and stay.

### Sizes and checks [M]

- Rust: 71,137 lines, 43,157 prod. The 28 files naming a protocol crate hold 17,645 prod lines (32,206 with their tests), which is by chance the size of io-imap's port. Production code names a typed error variant of the libraries on 110 lines.
- Java: 82,481 main lines. The client module is 9,786 lines in 125 files, of which the 12 JNI-facing ones hold 4,095; the store driver (app/src/main/java/org/pimalaya/pimdir) is 9,930 lines in 24 files.
- CI (.github/workflows/tests.yml): `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, `gradle :app:testDebugUnitTest`. The bridge has no cargo feature, so one build. audit.yml runs `cargo deny check` on every push, and deny.toml allows no git source. No live job.
- Tests: 750 Rust `#[test]`, all JVM-free, over byte-level doubles implementing `Host` (client/fake.rs `FakeServer`, 367 lines; 38 scripted IMAP tests, 14 SMTP, 37 throttle, 15 trust). 1,098 JVM `@Test` in 172 files loading the host build of the library; most fake the domain clients; ThrottleStopTest drives the real bridge and transport against a TLS loopback server, TransportTest the transport alone. 15 live `@Test` in app/src/e2eTest (23 files, task `:app:e2eTest`), run by hand, never by CI.
- No oracle asset, and no released binary: version 0.3.0, versionCode 8, the only tag is `root`, CHANGELOG.md has only `[Unreleased]`.

## 2. What the libraries offer now

All twelve are on `coroutine-v2` (io-pimdir on master, by ruling). Read in their working trees and port logs:

| Crate | Coroutines | Client trait pair | Names of the bridge that moved | What reaches the app |
|---|---|---|---|---|
| io-http | `HttpSend`, an exchange request with an owned response, in the `Http` vocabulary; `http11_send` on a stream the caller holds; `HttpLayer`, one connection per origin | `HttpClient`, `HttpClientAsync` | the embedded `Http11Send` is gone; request and auth types stay | a redirect is a 301, 302, 303, 307 or 308 only; `Content-Length` regenerated; a head holding a control character refused unsent |
| io-webdav | `async fn`s over `HttpSend` (`webdav_sync_collection`, `carddav_card_multiget`) | `WebdavClient`, `WebdavClientAsync`, state in a `WebdavContext` | `WebdavAuth` gone (the whole `Authorization` value, optional), both yields gone | discovery asks `HttpRedirectDecide` proposing `Stop`; request bodies no longer logged |
| io-jmap | `async fn`s, one exchange `jmap_send` | `JmapClient`, `JmapClientAsync` | `JmapRedirectYield` gone, outputs lost `keep_alive` | `jmap_session_get` follows a same-origin redirect itself, asking the host; download and upload fail a redirect with `UnexpectedRedirect` |
| io-msgraph | `async fn`s, targets singular (`msgraph_message_list`), page size a trailing argument | `MsgraphClient`, `MsgraphClientAsync` | 28 plural names, `keep_alive` | a link off the Graph origin refused before anything is asked |
| io-gmail | `async fn`s, `gmail_batch`, history poll one round per call (unused here) | `GmailClient`, `GmailClientAsync` | `GmailSendOutput` gone, plural names | request bodies no longer traced |
| io-gcal, io-gpeople, io-gtasks | `async fn`s taking the `Authorization` value | `GcalClient`, `GpeopleClient`, `GtasksClient` and their `Async` twins | `GcalSendOutput`, `GpeopleSendOutput`, `GtasksSendOutput` gone, plural names | tab and DEL refused in a header value too |
| io-imap | `async fn(io, handle, ..)` over the net group and `ImapTagNext`; responses framed in the host's read buffer; the streamed batch asks `ImapMessageBodyStart`, `ImapMessageBodyChunk`, `ImapMessageBodyStream`, `ImapMessageBodyEnd` | `ImapClient`, `ImapClientAsync`, its commands bound to the `Imap` vocabulary | `ImapCoroutine`, `Fragmentizer` resumes, `ImapMessageFetchStreamBatchYield` gone | a stale completion or `+` is skipped; `ImapClientError::is_connection_lost` |
| io-smtp | `async fn`s over the net group | `SmtpClient`, `SmtpClientAsync` | `SmtpCoroutine` gone | STARTTLS refuses an injection itself; `SmtpDataError::Unconfirmed` names a body sent whose reply failed; a 421 loses the connection |
| io-pim-discovery | `async fn`s over the `Discovery` vocabulary (net group, `HttpSend`, `HttpRedirectDecide`); the URL-keyed stream pool is gone | `DiscoveryClient`, `DiscoveryClientAsync` | `DiscoveryDnsMx`, `DiscoveryPacc`, `DiscoveryIsp` and seven more renamed to functions | one DNS-over-TCP connection per coroutine; answers matched to their question; a document fetched across origins is `Unauthenticated` |
| io-oauth | `oauth20_access_token_request`, `oauth20_access_token_refresh`, `oauth20_client_register`, one `HttpSend` each | `Oauth20Client`, `Oauth20ClientAsync` | the three `*Result` enums gone | registration carries no client authentication |

Every crate keeps a `client` feature pulling neither a std client nor pimalaya-stream, and `ical`, `vcard` and the discovery mechanism features keep their names: no feature of rust/Cargo.toml is renamed. About 450 library names used by the bridge were checked against the `coroutine-v2` trees: each is kept, became a function, or is a plural renamed singular.

Gaps and moving parts:

1. `jmap_blob_download` (io-jmap src/rfc8620/blob_download.rs:102) always sends `Authorization` and fails a redirect with `UnexpectedRedirect`, never asking `HttpRedirectDecide`. cairn/spec/network-trust.md requires a download redirected to a CDN to be followed without the token (pump 4 does it with `CrossOrigin::Anonymous`). Question 4. Closed upstream on 2026-12-07: io-jmap 65a4bdd asks `HttpRedirectDecide` for a download (with io-http 3b6785f never following a redirect leaving https), and `Jmap::download` calls `jmap_blob_download` once, the pump deciding by `Redirects` with `CrossOrigin::Anonymous`.
2. The audit lane (~/code/pimalaya/.lanes/audit-2026-12-06) still moves APIs before the libraries' 1.0.0: a base crate io-google under the four Google crates (their `SendError` and `ApiError` types, which error.rs downcasts and client/throttle.rs parses), one error type per protocol, the query module in io-http. A port started before they land redoes error.rs and five connectors.
3. io-free's requests spec says a host SHALL offer the ALPN protocols a TLS session asks. Transport.java offers none, and the platform API to do so needs Android 10 while `minSdk` is 26 [E]. Question 5.

### Differences a user could meet, all inherited

Under the target of section 3 the transport policy is untouched, so the list is short: (a) the `error` text of a failed reply reads as the library's error chain, one level per message, joined by the bridge; `status` and `refused` do not move; (b) a 300, 304 or 305 carrying a `Location` fails with its status where it failed as an unexpected redirect; (c) a redirect of a request that is not safe (a JMAP upload) is no longer followed on its own origin either; (d) a token holding a tab or a DEL is refused before anything is sent; (e) DNS answers are matched to their questions; (f) an autoconfig or PACC document fetched across origins is marked unauthenticated; (g) request bodies leave the debug logs. Not inherited here, because the app takes neither pimalaya-stream nor `HttpLayer` in this round: the proxy refusals, the one-minute deadlines, and the resend of safe methods only. None is a BREAKING entry: the app has no release, no config key and no CLI, so they are "Changed" lines of whichever version ships them (0.3.x or 0.4.0).

## 3. The target

**One host, Java's answers.** The bridge keeps its `Host` trait and `JniHost` as the seam to the app. Above it, one set of net answers and four pumps on io-free's `Pump` replace the twenty:

| Pump | File | Vocabulary | Answers |
|---|---|---|---|
| (net answers) | client/net.rs (new) | io-free's net group | `NetRead` and `NetWrite` by `Host::read` and `Host::write` on the stream's URL, through the cleartext-credential check of client/trust.rs as on master; `NetTlsUpgrade` by `Host::starttls`; `NetClose` by `Host::reset` |
| HTTP | client/http.rs (new) | io-http's `Http` | `HttpSend` by running `http11_send` over the net answers, each byte still passing `Client::http_write` and `Client::http_read`, so throttling, pacing, the resend and the settle rules of client/throttle.rs are untouched, each stream keyed by the URL its connector names as the runners do; `HttpRedirectDecide` by the rules of `Redirects::follow` (five hops, never off https, another origin refused or followed without the credential) |
| IMAP | mail/imap.rs | the bridge's own: net group, `ImapTagNext`, the four body requests | tags from `ImapState`, bytes from the net answers, each body to its file; the read buffer lives in `ImapState` in place of the `Fragmentizer` |
| SMTP | mail/smtp.rs | io-smtp's `Smtp` | the net answers |
| discovery | account/discovery.rs | io-pim-discovery's `Discovery` | DNS over TCP by the net answers on the `tcp://` stream, `HttpSend` by the HTTP pump's exchange without throttling (as pumps 16 to 20 do), `HttpRedirectDecide` as the coroutine proposes |

Each protocol runs over one vocabulary, so no coroutine is compiled twice (io-free cairn/spec/vocabulary.md). Each pump takes the coroutine as `Pin<&mut dyn Future>`, the shape of Himalaya's src/http.rs, so the loop compiles once per output type. A nested native call (the offline engine's `serve` upcall re-entering an export) builds its own pump; nothing is shared between calls but what `ImapState` already holds.

**Blocking.** A native call blocks a Java thread and every upcall is synchronous: no runtime, no `Async` twin.

**No client trait pair, a pump over requests.** Evidence: the bridge calls no client method (0 `ClientStd`), runs its coroutines itself at about 200 sites and matches typed error variants on 110 lines; a trait's `run` folds every error into `XClientError` and its methods read a context (`WebdavContext`, a session, `http_auth`) the bridge already holds per call. `ImapClient`'s commands are bound to the `Imap` vocabulary, while the streamed batch needs a wider one. The pumps return the coroutine's own `Result`, so `try_run`, `run_changes` and `run_sync_collection` keep their callers. Question 3.

**Where things are answered.**

| Concern | Answer on Android |
|---|---|
| TLS, trust, hostname | Transport.java, the platform's; no ALPN (question 5) |
| Proxy | none, as on master |
| Deadlines | Transport.java: 10 s connect, 30 s read. The libraries read without a deadline of their own, as their docs ask of a host |
| Stop | `Transport.stopWaits()` and the thread's interrupt cut the bridge's own waits (`Host::sleep`); no IDLE, event source or history poll is driven, so no coroutine waits or asks `TimeSleep` |
| OAuth refresh | Java decides (a 401, under the credential's process-wide lock) and calls one export, which runs `oauth20_access_token_refresh` as one exchange |
| Secrets | Java's `SecureStore`; the account JSON rides in per call |
| Clock, randomness | the bridge's own (`Host::now`, `rand`), passed as values; no `TimeNow`, no `RandomBytes` asked |
| Host failures | `BridgeError` implements `Error`, travels inside `NetError::failed` and is found back by downcast in error.rs, so the outer and inner errors of `try_run` stay apart |

**A process Android may kill at any time.** Nothing durable lives in the bridge: the sockets, the pool and the pending waits are Java's and die with the process; the JMAP session cache and the Gmail pacing are statics rebuilt on demand; tokens and the sealed pending grant are Java's. io-free adds no state that outlives a call. The one window is unchanged: a kill between a token endpoint's answer and Java's write loses a rotated refresh token, and the account signs in again [E]. `HttpLayer` would be the first Rust state tied to the sockets' life, which is why it is kept out of this round (question 2): per call it would open a connection per verb, against cairn/spec/offline-store.md "A pass opens its connections once"; kept across calls it needs a native peer owned by `Transport`.

**Deleted** [E]: the twenty pump loops and their wrappers (about 550 lines), `Redirects::request` and `strip_authorization` in client/trust.rs (about 60), the `Fragmentizer` plumbing, `handed` in mail/smtp.rs if `SmtpDataError::Unconfirmed` proves equivalent (risk 3). Added: client/net.rs and client/http.rs (about 350). The 28 files should end between 17,000 and 17,700 prod lines.

**Untouched.** Every Java file. `Host`, `JniHost`, client/fake.rs. client/throttle.rs but its two entry points. io-pimdir at 1.0.0 with `indexer`: it pulls no io-* crate (mime-rs, vcard-rs and ical-rs only), the bridge keeps driving `PimdirSync`, `PimdirUpgrade`, `PimdirMutate` and `PimdirIndexRefresh` by `resume`, answered through `Host::serve` and the index's `Step { sql, args, read }`. Two coroutine models then coexist in the library; the seam is `Host::serve`, where the engine's remote yields leave Rust and come back as separate native calls. io-pim's capability catalogue is not proposed: sending here is queued through the store and needs the typed uncertainty of mail/smtp.rs, so it would delete no line [E] and add a crate.

**From the siblings.** Nothing in code: cardamum, calendula, neverest and carillon name `ClientStd` 106 to 206 times each over pimalaya-stream's `std` and hold 1 to 4 hand pumps [M]; their move is the opposite one. From Himalaya, two shapes: the object-safe pump of src/http.rs and the scripted net double of src/http_script.rs (112 lines). The closest existing code is io-pim-discovery's std client (src/client.rs, lines 1053 to 1106), one loop answering the net group and `HttpSend`.

## 4. Steps

Each slice ends on its check; "gate" is `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked`, `cargo deny check` and the two gradle unit test tasks, run by the one controller (a gradle gate cross-compiles the bridge for four ABIs).

- **0. Fit spike**, throwaway, in a scratch copy, before the libraries' 1.0.0: the net answers, the IMAP pump and one HTTP connector (calendar/gtasks.rs, the smallest) against the `coroutine-v2` trees. Check: it builds and the copied tests of those files pass; its output is a list of library gaps, filed in the libraries while a break is cheap.
- **A. Baseline** on the branch's first commit, tests only: the commit of master recorded; the 750 Rust and 1,098 JVM test names; the library's size per ABI; the oracle. Oracle tier 1: golden replies and request bytes of a fixed operation list per backend over `FakeServer` and the IMAP and SMTP scripts, recorded on master's code (the `error` text left out, question 6). Tier 2: one JVM class in the manner of ThrottleStopTest, a TLS loopback server and the real exports, about ten calls. Tier 3: the e2e suite (question 7).
- **B. Net answers, IMAP and SMTP**: client/net.rs, mail/imap.rs, mail/smtp.rs, mail/session.rs; only io-free, io-imap and io-smtp change version, which should build while the HTTP crates stay [E]. IMAP is the template, as in the family. Check: gate, tier 1 for mail, a fresh review.
- **C0. HTTP switch**, controller: the ten HTTP crates change version at once; client/http.rs, client.rs, error.rs; then calendar/gtasks.rs as the template and client/jmap.rs for redirects and several origins. The tree does not build until C2.
- **C1. Fan-out**, seven parallel agents on disjoint files, no build: calendar/gcal.rs; contact/gpeople.rs; mail/gmail.rs; Graph (client/msgraph.rs, contact/msgraph.rs, calendar/msgraph.rs, calendar/todo.rs, mail/msgraph.rs); WebDAV (client/webdav.rs, contact/carddav.rs, calendar/caldav.rs); JMAP domains (contact/jmap.rs, calendar/jmap.rs, mail/jmap.rs, mail/jmap_step.rs); onboarding (account/discovery.rs, account/oauth.rs, account/identity.rs, ffi/account.rs). Controller only: rust/Cargo.toml, client.rs, client/http.rs, client/throttle.rs, client/trust.rs, error.rs, calendar.rs, contact.rs.
- **C2. Join**: gate, tier 1 and 2, sizes, stop criteria.
- **D. Fresh review**, four reviewers who wrote none of it (host core; mail sessions; HTTP connectors; onboarding), each fix with a test failing before it.
- **E. Land**: tier 3, the owner's device checklist, lib.rs header, CONTRIBUTING.md (architecture, toolchain floor 1.92), CHANGELOG.md, fold, log, one squash commit.

Not parallel: 0, A, B, C0 in that order (C0 reuses B's net answers); C1 only after the template; D after C2. If the port runs on published 1.0.0 crates, C0 and C1 could build slice by slice by keeping unported files on io-http 0.9 under a renamed dependency, two versions meeting only in commits that never reach master: that needs the owner's word (question 1).

## 5. Stop criteria

- S1. A test of master dropped, or its expectation changed, without a written reason in tasks.md: of 750 Rust, 1,098 JVM, 15 live.
- S2. Tier 1 or tier 2 differs outside the seven differences of section 2, or a JVM test green at A fails.
- S3. The 28 files exceed 20,292 prod lines (17,645 plus 15 %).
- S4. A behaviour change missing from delta.md; a defect found on the way is fixed apart, with a test failing on master.
- S5. In place of io-free's allocation rule, which has no test here: rust/Cargo.lock gains any package but io-free, or the arm64-v8a library grows more than 5 % over step A.
- S6. A line changes under android/: the Java side is the fixed half of the oracle.

## 6. Order and prerequisites

- **Place.** Last of wave 4, after Himalaya, cardamum, calendula, unfog, neverest, carillon, ortie and sirup: checked, the family plan still says so and its reason is stronger than it knew. This is the only application host of the family that is not built on `NetHost`, so it is the only one to exercise `http11_send` on a foreign transport, `NetError::failed` around a JNI error and a host without ALPN. Hence step 0 before the libraries freeze.
- **Before the first line.** The audit lane's second wave landed (io-google, error types). The libraries merged and released at 1.0.0 (question 1). Question 4 settled in io-jmap. The device tests that close mail-sync-robustness, mail-load-more and its three siblings, jmap-release-readiness, background-check and the live checks of google-sync, run on master's code and archived: they are the acceptance of the code this change passes through.
- **Changes that collide.** network-trust-hardening (L1, the resend of a PUT or DELETE after a read timeout and the 503 retry of a POST, and M6, duplicate writes: both in client/throttle.rs and mail/smtp.rs, not to be fixed inside the port); network-warnings (TLS versions in Transport.java, redirects to private addresses, a public suffix list in client/trust.rs); oauth-hardening (M2, L3 and H3 need library changes, which now land on 1.x only); the-app-follows-neverest-v1 and follows-storage-draft-17 (offline.rs and ffi/, io-pimdir side: finish first); e2e-suite (the live gate; its open IMAP finding, a body filed under another mailbox's message, must not be confused with a regression); release-supply-chain, production-release, fdroid-release, oauth-verification (question 1).
- **Shared with siblings.** The app's written redirect rules (cairn/spec/network-trust.md) answer what Himalaya left open as "a redirect policy of its own". Question 4 serves every JMAP consumer. The Linux client drives io-pim-discovery too, on a host of its own.

## 7. Risks

1. error.rs `http_status` and `refuses` find library errors by downcast along the source chain; the ports moved the nesting and the audit lane will move the Google types. Detected by tier 1 replies for 401, 404, 409, 412 and 429 on each backend.
2. app/src/main/java/org/pimalaya/calendar/CalendarEngine.java:637 reads throttle words in the text of a 403. The joined chain must keep the server's message. Detected by a golden on that reply and the classifier's JVM test.
3. mail/smtp.rs `handed` marks a send uncertain once the final dot is on its way; `SmtpDataError::Unconfirmed` only past the terminator. A drift sends a message twice or parks one that went. Detected by the 14 scripted SMTP tests; `handed` stays in the net answers if they disagree.
4. mail/imap.rs: bytes past a completion now wait in the read buffer held by `ImapState`. A session reopened after `out_of_step` must start on an empty buffer, or a late answer is read as the next command's, the class of cairn/spec/mail.md "A dead connection is dropped, never read again". Detected by a new scripted test and the 38 existing ones.
5. The scripted IMAP and SMTP tests assert client bytes, and `FakeServer` tests the URL a request was written on; the new coroutines may frame a literal, order a command or address a stream otherwise. Each changed expectation is an S1 line.
6. account/discovery.rs:380 (`run_mechanism`) resumes a transport failure as an end of stream so a mechanism falls back; the new coroutines receive the failure itself. Detected by tier 1 cases "resolver unreachable" and "well-known refused".
7. account/oauth.rs `oauth_post_request` sets `Host` with its port, "the one the Fastmail flow was verified with"; io-http now generates `Host` when unset and omits a default port. Detected by a golden of the token request bytes and the Fastmail live target.
8. `Client::http_read` hands back a whole throttled answer, up to 256 KiB, larger than a read buffer's free space. The net answers must spread it over several reads. Detected by a throttle test with a 200 KiB 429 body through the new path. Covered by net-reads-and-stale-streams (2026-12-14): the bridge reads at most the spare and carries the rest of a whole answer to the next read.
9. Size: async state machines under `opt-level = "s"` and fat LTO, four ABIs (arm64-v8a in the tree: 11,619,568 bytes, built 2026-11-28, profile not checked). Detected by S5.
10. A git pin reaching master makes F-Droid's source build fetch a branch, and master's deny.toml would then have to allow the organisation too. On the branch, deny.toml allows the pimalaya organisation so audit.yml passes there. Detected by a line of tasks.md: no `git =` in rust/Cargo.toml and `allow-git = []` alone in deny.toml before the squash.

## 8. Cost [E]

The 28 files weigh one io-imap, but call sites are rewritten, not coroutines: spike 0.1, baseline and oracle 0.2, step B 0.3, C0 0.2, C1 0.3, C2 and D 0.25, E 0.15, in all about 1.5 units. Four nights (spike; A and B; C; D and E), plus the owner's device checklist, which includes a day of background sync. Question 2 decided the other way adds about 0.4 unit and a Java change.

## 9. Open questions for the owner

1. **When, against the store releases and the libraries' 1.0.0.** Recommended: the spike before the libraries merge to master; the first public release (fdroid-release, 0.3.0) cut from master untouched; the port on published 1.0.0 crates, so the tree never holds a git pin. Porting before that, on git pins, costs: deny.toml opened to the pimalaya organisation, an F-Droid recipe fetching branches, APIs still moving under 28 files, the HTTP slices unbuildable until their join (same version number on both sides), and a first public release on a network path a few days old or delayed by it. Waiting costs: until the port, a fix the released app needs in a library needs a maintenance branch cut from its 0.x tag. With published crates, may unported files stay on io-http 0.9 under a renamed dependency in the branch's intermediate commits?
2. **Where HTTP connections are kept.** Recommended: this round keeps Java's pool and client/throttle.rs as they are, and a later change moves the pool into `HttpLayer`, held by a native peer of `Transport`, with a handle-keyed Java transport and the throttle read off `HttpResponse` (about 270 lines of head and chunk parsing deleted, its 37 tests revisited). Doing it in this round costs: Transport.java (409 lines) and TransportTest (268) rewritten, one new export, a PUT or DELETE lost on a reused connection no longer sent again (cairn/spec/mail.md modified; it also settles half of network-trust-hardening L1), the transport's second cleartext check reworked, S6 dropped.
3. **No client trait pair.** Recommended: none implemented, pumps over requests. The other way is about twelve implementations of 25 lines and the 110 lines of typed matches re-nested under `XClientError`, for call sites that never used a client.
4. **A JMAP download redirected to a CDN.** Recommended: io-jmap asks `HttpRedirectDecide` for a download, as `jmap_session_get` does, before its 1.0.0. Otherwise the bridge follows it itself with a bare GET, about 30 lines of glue per JMAP application.
5. **ALPN.** Recommended: the transport keeps offering none in this round and the spec records it as the host's limit; offering it on Android 10 and later is a change of its own, beside network-warnings. Offering it now means a Java change and a behaviour that differs by Android version.
6. **What the oracle compares.** No released binary exists: recommended baseline, the first public tag if it is cut before step A, else master's head; `error` texts excluded but for the case of risk 2. Comparing texts is not possible, the libraries reworded them.
7. **Live runs through CI.** The e2e suite was designed to run by hand with secrets from the environment. Recommended: a `workflow_dispatch` job running `:app:e2eTest` on the Fastmail, Google and Microsoft test accounts, its secrets set by the owner. Without it, step E's live check is the owner's own run; no agent runs it.
8. **F-Droid while the branch holds git pins.** Answered by the owner on 2026-12-07 ("on est pas encore sous F-Droid, donc on peut git pin le temps de tester"): the port runs on git pins for the test period, and deny.toml allows the pimalaya organisation's git sources meanwhile. Both the pins and that allow-list go away before any F-Droid build, which takes released crates only (to confirm when the F-Droid recipe is written). F-Droid builds from source, and its scanner refuses or flags dependencies fetched from GitHub branches.

## Owner's word and defaults, 2026-12-07

- Question 1 is answered by the owner's word, relayed by the planning session: "sur des branches coroutine-v2 comme himalaya". The port runs now, on git pins, on a `coroutine-v2` branch, as Himalaya's did; step 0 (the throwaway spike) is folded into step B.
- So deny.toml opens its sources to the pimalaya GitHub organisation (`allow-org = { github = ["pimalaya"] }`) and rust/Cargo.toml carries a `[patch.crates-io]` block of git pins. Both live on the `coroutine-v2` branch only and never reach master: the squash of step E removes the pins and restores `allow-git = []` alone, released 1.0.0 crates in their place (risk 10).
- The glue workarounds stay as they are, the blob download redirect of client/jmap.rs included: no library change is decided. Superseded later on 2026-12-07: the owner granted the io-jmap fix, and the download redirect loop is gone (see gap 1).
- Questions 2 to 7 take the recommendation as a default, to be confirmed by the owner: Java's pool and client/throttle.rs kept (2), no client trait pair (3), the CDN download followed by glue until io-jmap asks `HttpRedirectDecide` (4), no ALPN (5), master's head as the baseline with `error` texts excluded (6), the live check left to the owner (7).

## Owner points from the step D review, 2026-12-07

No change made; each is the owner's to rule.

- (a) Pre-existing, proposed apart: a Graph `sendMail` or a Gmail send answered 500, 502, 503 or 504 after going out whole reads as not taken (mail/msgraph.rs `send_taken`, mail/gmail.rs `send_taken`: a status Graph or Gmail answered is `Api`), so a retry can send the message twice, where client/throttle.rs itself says a 503 may follow work a server applied. Master reads it the same way. Read again on 2026-12-07: the point does not hold, the verdict being made in mail/session.rs `Refused::http`, where `uncertain` makes a 500, 502, 503 or 504 uncertain whatever `send_taken` says, as cairn/spec/mail.md requires; only an end-to-end test is missing, proposed in cairn/changes/a-gateway-error-after-a-send.
- (b) The redirect chain of client/http.rs (`HttpRedirectState`) is kept per `Client::http` run, not per request: right for today's callers, each run asking one discovery chain; a run asking several would share one five-hop bound.
- (c) Graph page links go through `parse_graph_url` and a raw `msgraph_send` on the fixed Graph stream: no credential can leave Graph's own connection, as on master; `msgraph_page_get` would add io-msgraph's explicit refusal of a link off Graph's origin.
