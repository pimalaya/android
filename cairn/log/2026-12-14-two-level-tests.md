---
cairn: log
change: two-level-tests
date: 2026-12-14
---

# The bridge tests on two levels

GUIDELINES tests-002 and the owner's rulings of io-free cairn/changes/family-two-level-tests, carried out on the inventory of cairn/changes/two-level-tests (questions 1 to 5 taken as proposed, 6 to 18 left open). The change stays active for the owner's rows. No behaviour change, no spec requirement moved.

## What landed

- The 302 Rust tests that ran the backends through a `Host` standing in for the Java transport are rewritten: pure unit tests of extracted decisions (U and P rows), library coroutines resumed by hand (C rows), or deleted where another test covers them (D rows, listed with their covers in tasks.md). rust/src/client/fake.rs, rust/src/app/random.rs (the counted random module and its cfg switch), the scripted IMAP, SMTP and HTTP hosts and every provider model are gone; `JniHost` is the only `Host`. `Host::now` is deleted and `Host::sleep` has no default.
- The ordered orchestrations are app-owned io-free coroutines unit tested by hand: `ImapRelocate` (mail/imap/relocate.rs), `ImapFloor` (mail/imap/floor.rs), `JmapSend` (mail/jmap/send.rs), `JmapCardRound` (contact/jmap.rs), `GcalSeriesCreate` and `GcalEntryUpdate` (calendar/gcal/write.rs), `GraphSeriesCreate` and `GraphEntryUpdate` (calendar/msgraph/write.rs). All but `ImapRelocate` yield app-level steps that the production driver runs one at a time as before, so each keeps its requests and their order.
- Test code out of production files: the shape and search test helpers moved into the tests using them, and the helpers shared through `pub mod tests` copied into each module (ruling 5).
- Imports: inline-qualified paths and macros replaced by `use` and the bare name (crate-004), `super::` gone from the tests.
- Java: `MailFill.Host` and MainActivity's overridable sync hooks gone; PimdirEngineTest and CalendarPoolTest run the real engine over a fake bridge client; ThrottleStopTest's loopback stub replaced by a pure Rust test and a JVM test of `Transport.pause`; the e2e suite now sends over JMAP on `fastmail-jmap`.

## Counts

rust/ lib binary 777 passed and 1 ignored before, 780 and 1 after; :app 1,084 before, 1,083 after; :client 15 before, 17 after.

## Left

search/coverage.rs `coverage`, search/floor.rs and calendar/vectors.rs (questions 7, 8), `MailBodies.Host`, the Java K rows and seams of questions 11 to 15, and the e2e gaps needing an account or a token; see tasks.md.
