---
cairn: tasks
change: the-bridge-on-endpoints
---

# Tasks

"Gate" is `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` and `cargo deny check` in rust/, the JVM unit tests, and `bash cairn/verify.sh`. No live run and no device without the owner's grant.

## 1. Relock

- [x] The family crates of rust/Cargo.lock at the head of their branch (check: 11 moved, no other dependency in the diff)
- [x] rust/src/mail/smtp.rs follows io-smtp's `capabilities` field (check: clippy)

## 2. Catalogue

- [x] Time module, its waits through `Host::sleep` (check: `a_sleep_cut_short_interrupts_the_coroutine`)
- [x] Process module refusing every command (check: `a_secret_command_fails_with_the_reason`)
- [x] Net module opening `NetEndpoint::Tls`, refusing what Java cannot serve (check: four unit tests in rust/src/client/net.rs)
- [x] A plain TCP stream carries no credential (check: `a_plain_tcp_stream_carries_no_credential`)
- [x] The mail endpoints compile on the bridge's vocabulary (check: `the_mail_endpoints_run_on_the_catalogue`)
- [x] JVM unit tests on the new library: 1,083 of the app (3 skipped) and 18 of the client
- [x] Review by the controller before step 3

## 3. A session outlives its app

- [x] io-pim: the sentence binding a session to one app corrected, in the code and the spec (io-pim's own change)
- [x] The handle table and the read buffers kept in the mail session, lent to each call (check: `a_session_opened_in_one_call_lists_in_the_next`, failing on the code of step 2 with "No stream open as 0")
- [x] A handle whose connection dropped opens no other in silence (check: `a_handle_whose_connection_dropped_opens_no_other`, failing once the refusal is taken out)

## 4. IMAP and SMTP sessions on endpoints

- [x] Owner's answers to questions 1 to 4 (2026-12-25, in proposal.md)
- [x] io-pim moves from the dev-dependencies to the dependencies
- [x] IMAP: opening, sign-in, reopening and closing by the endpoint (check: rust/src/mail/wire.rs, its sequences captured from the code of step 2 first; the differences are listed in proposal.md)
- [x] Java's cleartext guard covers `tcp` (check: `aPlainTcpStreamCarriesNoCredential`)
- [x] io-smtp keeps a failed submission's error as the origin (check: `a_failed_send_keeps_its_error_as_the_origin`; its own spec and log are left to that repository)
- [x] SMTP: opening, sign-in and closing by the endpoint (check: refused, transient and uncertain sends told apart as today, one wire test each)
- [x] io-smtp pushed, then its path patch in rust/Cargo.toml back to git
- [x] Review by the controller, JVM unit tests on the new library
- [ ] The e2e suite on the new library, run by the owner

## 5. Verbs with a counterpart

- [ ] IMAP: mailbox list, flag write, copy, append, one at a time (check: same commands on the wire)
- [ ] IMAP: move, blocked until a move answers its new ids
- [ ] IMAP: a command naming UIDs compares the `UIDVALIDITY` of its `SELECT` with the one of the listing they come from, and is refused when they differ, as Neverest does since 2026-12-26: a mailbox renumbered between a pass's listing and its writes has another message flagged, moved or deleted. Places: rust/src/mail/imap.rs (the four commands naming UIDs) and rust/src/mail/imap/relocate.rs, the value coming from the two listings alone. Confirmed by reading only (audit of 2026-12-25, C5); before the publication
- [ ] Gmail, Graph and JMAP, blocked until the pacing exists (R7)

## 6. Sync verbs

- [ ] Blocked: the family's sync design is not settled

## 7. Contacts, calendars and tasks

- [ ] Contacts and calendars, blocked on R7 and step 6
- [ ] Tasks, blocked: no io-pim domain (question 6)

## 8 and 9. Closing

- [ ] Gate, then the e2e suite run by the owner
- [ ] delta.md folded into cairn/spec/network-trust.md and cairn/spec/mail.md, a cairn/log/ entry written
