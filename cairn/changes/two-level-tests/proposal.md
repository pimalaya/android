---
cairn: change
id: two-level-tests
status: active
created: 2026-12-14
---

# Two test levels

## Why

GUIDELINES tests-002 (ruled 2026-12-14) and the owner's rulings 1 to 9 of io-free cairn/changes/family-two-level-tests: unit tests live in src/, touch no network and drive a coroutine by hand; integration tests run production through the public interface against real implementations (the test accounts, a local container, the OS); a hand-written peer or a host or network module standing in for the real one is a fake; production holds no test code; a host or session failure policy becomes a pure decision (ruling 3); an application orchestration whose command order matters becomes an app-owned io-free coroutine unit tested by hand (ruling 6); in an application a helper several test modules need is copied into each (ruling 5); integration gaps are filled (ruling 8).

What this repository has today, read at 0dfc6904 on branch coroutine-v2 (2026-12-14):

- The Rust bridge (rust/, a cdylib whose modules are all private) holds 778 tests, all in rust/src/, in 69 files and one test binary (777 run, 1 ignored). There is no rust/tests/: a cdylib exposes nothing a tests/ crate could link, so the bridge's public interface is JNI, seen from Java. 302 of the 778 run the real backend structs through the real `Client` over a module standing in for the Java host: `FakeServer` and `FakeOnce` of rust/src/client/fake.rs (production file, `#[cfg(test)]`), or a `Host` scripted inside a test module (`Scripted`, `Boxes`, `Holding`, `Chunks`, `Pooled`, `TcpResolver`). Each implements `client::Host` in place of `JniHost`, under the `app!` catalogue's net module: a fake under ruling 2, never a hand driver. No test of the bridge drives a coroutine by hand through a helper, so there is no H row, and none installs a process-global instrument (G).
- The JVM tests (android/app/src/test, android/client/src/test) hold 1,099 tests in 172 files (1,084 in :app, 15 in :client; 156 test classes and 16 helper files), 136 files under Robolectric. They load the real host libpimalaya.so and run SQLite 3.18.2 natives through two Robolectric shadows. Robolectric tests are unit tests; java-011 lets them fake only the bridge client.
- The e2e suite (android/app/src/e2eTest, cairn/changes/e2e-suite) runs the engines headless against the test accounts: 15 tests in 7 classes over the mail, contacts and calendar targets (50 cases on its last full run), by hand only (.github/workflows/e2e.yml, `workflow_dispatch`). It is this app's integration level.

This revision replaces the inventory written earlier on 2026-12-14, before rulings 2, 5, 6, 8 and 9 and before the hand-driver correction. Its rows, targets, line ranges and reasons are kept; its categories are redrawn (O rows for ordered orchestrations, F for the one row that leaves the crate, one rule between U and P), its old questions 3, 4, 6, 7 and 10 are answered by the rulings, and the Java side is inventoried in full. It changes no code; the work is in tasks.md and waits on the questions below. The Android app takes no store lock by the owner's decision: no row or gap asks for one.

## Counts

Tests per location before the change:

| Location | Tests | Files |
|---|---|---|
| rust/src (unit binary) | 778 (777 run, 1 ignored) | 69 |
| rust/tests | 0 | 0 |
| android/app/src/test (JVM, Robolectric in 136 files) | 1,084 | 169 |
| android/client/src/test (JVM) | 15 | 3 |
| android/app/src/e2eTest (accounts, by hand) | 15 | 7 test classes, 23 files |

Categories (one row per test that is not a conforming unit test; Java rows are counted per test class, by the fake that keeps the class outside java-011):

| Category | rust/src | JVM src/test | e2eTest | Total |
|---|---|---|---|---|
| D duplicate | 34 | 0 | 0 | 34 |
| U unit rewrite | 149 | 50 | 0 | 199 |
| H hand driver in tests/ | 0 | 0 | 0 | 0 |
| F fake-module test | 1 | 10 | 0 | 11 |
| C coroutine by hand | 3 | 0 | 0 | 3 |
| O orchestration coroutine | 16 | 0 | 0 | 16 |
| P policy decision | 99 | 0 | 0 | 99 |
| G global instrument | 0 | 0 | 0 | 0 |
| I integration | 0 | 0 | 15 | 15 |
| K keep (pending Q11, Q12) | 0 | 110 | 0 | 110 |
| Rows | 302 | 170 | 15 | 487 |
| Unit tests already conforming, counted only | 476 | 929 | 0 | 1,405 |
| All | 778 | 1,099 | 15 | 1,892 |

- D: covered elsewhere, 26 by a library test, 1 by an e2e test, 7 by a pure test of this crate; deleted once the covering test is confirmed (Q1, Q2).
- U: the app's own mapping, parsing or decision on a success path, rewritten as a pure unit test of the function named (most need it extracted first); on the Java side, a class rewritten to fake only the bridge client.
- F: the Rust row moves to io-pim-discovery as a hand-driven test and is deleted here; the Java rows run against a hand-written loopback stub (Q12).
- C: a coroutine of a library driven by hand from the bridge's unit tests (io-pimdir `PimdirMutate`, io-msgraph's get coroutines).
- O: eight app-owned io-free coroutines to create: `ImapRelocate`, `ImapFloor`, `JmapSend`, `JmapCardRound`, `GcalSeriesCreate`, `GcalEntryUpdate`, `GraphSeriesCreate`, `GraphEntryUpdate`.
- P: a decision taken on a failure (retry, resend, reopen, settle, refused or transient, gone, uncertain, give up), rewritten over an extracted pure decision.
- I: the e2e suite against Google, Microsoft (IMAP) and Fastmail.
- K: Java classes resting on a platform or UI stand-in (AndroidKeyStore, CalendarContract, ContactsContract, an activity with no chrome) or a real OS socket, kept until the owner rules (Q11, Q12).
- The 476 conforming Rust unit tests include 22 on the SQLite floor (`#[cfg(test)] mod floor`, Q7), 2 that spawn the flake's SQLite floor binaries (rust/src/ffi/offline.rs), the vectors test of rust/src/calendar/vectors.rs (Q8) and 3 that only build a session with `fake::jmap_session` (mail/jmap/tests.rs `a_download_url_leaves_no_variable_behind`, `a_blob_id_is_encoded_rather_than_pasted`, calendar/jmap/tests.rs `the_default_is_the_one_jmap_names`). The 929 conforming JVM tests are 213 in 22 classes faking only the bridge client (java-011) and 716 in 102 classes faking nothing.

The old inventory's categories mapped: D34 U180 C2 P86 became D34 U149 C3 O16 P99 F1. 14 U and 2 P rows became O (ruling 6); 2 U rows became C (the io-msgraph coroutine is resumed by hand, no fake); the old C row of account/discovery.rs became F (its test belongs to io-pim-discovery); 24 U rows became P and 9 P rows became U under one rule: P is a decision taken on a failure, U a mapping or a decision on a success path (paging, batching, planning, sharing a run). Old L, B and K rows: none existed.

## Tests

Paths are under rust/src/. "Today" says what the test runs through. In the Target column, a function marked "extract" does not exist yet; the text after the target is the row's reason. Every fake named in Today is deleted with the rows it serves (see Fakes in test modules).

### rust/src/account/discovery.rs (2 of 3)

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_ipv6_resolver_is_reached_on_its_own_stream` | fake `TcpResolver` host (scripted DNS over TCP) | U | existing `client::net::tcp_url` (no test today). A NetConnect to an IPv6 host becomes the bracketed tcp URL the transport keys its stream by. |
| `a_first_resolver_stream_lost_is_dropped_unasked_again` | fake `TcpResolver` host (scripted DNS over TCP) | F | rewritten by hand in io-pim-discovery (DNS-over-TCP lookup coroutine, ReadFail on a new connection's first question, beside a_first_connection_failing_is_not_asked_again), then deleted here. io-pim-discovery must not ask again after a read lost on a fresh connection; the library tests only the connect-failure variant. |

### rust/src/account/identity.rs (12 of 13)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_grant_for_another_address_is_refused` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | extract `identity::judge(identity: &Identity, read: Result<Vec<String>, BridgeError>, address: &str, aliases: impl FnOnce() -> Result<Vec<String>, BridgeError>) -> GrantCheck`. check_grant's verdict: the profile and the send-as list both name another mailbox, so the grant is refused. |
| `a_calendar_grant_for_another_address_is_refused` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `identity::judge` with `Identity::Calendar`. The same verdict for the Calendar identity; Identity::of already has a pure test for both scopes. |
| `a_consumer_gmail_address_is_taken_in_any_spelling` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | existing `identity::gmail_mailbox` and `Identity::same`. Dots, plus tags and googlemail all fold to one consumer mailbox. |
| `the_gmail_spelling_stays_off_workspace_domains` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | existing `identity::gmail_mailbox`. The Gmail folding stops at the consumer Gmail domains. |
| `a_gmail_send_as_address_is_taken` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `identity::judge`, plus extract `gmail::send_as_addresses(aliases: Vec<GmailSendAs>) -> Vec<String>` from Gmail::send_as. An accepted send-as alias owns the address asked for. |
| `a_graph_proxy_address_is_taken` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | extract `identity::graph_addresses(me: GraphMe) -> Vec<String>`, plus `judge`. SMTP proxy addresses count as owned, compared without case. |
| `a_jmap_identity_is_taken` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `identity::judge` over the identities' emails. A JMAP Identity email owns the address asked for. |
| `an_address_on_no_alias_list_is_refused` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `gmail::send_as_addresses`, `identity::graph_addresses`, `identity::judge`. A pending send-as, a SIP proxy and an unknown identity do not own the address. |
| `the_same_address_in_another_case_is_taken` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `Identity::same`, `identity::judge`. The JMAP username is compared without case. |
| `a_username_naming_no_address_refuses_nothing` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `identity::judge`. A username with no @ gives the default GrantCheck. |
| `graph_names_the_principal_where_it_has_no_mail` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | U | `identity::graph_addresses`. A null mail falls back to userPrincipalName. |
| `an_unreadable_address_refuses_nothing` | fake `FakeServer` (`gmail`, `graph`, `jmap` handlers) | P | `identity::judge` with read Err. A failed read leaves the grant unjudged. |

### rust/src/account/oauth.rs (1 of 11)

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_oauth_failure_crosses_with_its_causes` | fake `FakeOnce` | D | android rust/src/error.rs a_coroutine_failure_crosses_with_its_causes (same crate, same assertion). The coroutine never touches the host; oauth_run's message is error::chain, which a pure test asserts identically. |

### rust/src/calendar.rs (3 of 4)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_floating_series_is_created_anchored_in_the_phones_zone` | fake `FakeServer` (`webdav::tests::cutting`, `refusing`) | U | pure test in anchor.rs composing anchor::anchored with GcalEvent::from_ical and MsgraphEvent::create_from_ical. Anchoring is pure-tested in anchor.rs and the JSON is io-gcal's and io-msgraph's from_ical; only the routing is the app's |
| `a_first_round_cut_short_is_not_complete` | fake `FakeServer` (`webdav::tests::cutting`, `refusing`) | U | calendar::into_event_delta (pure) plus extracted round_complete(backend, cursor, listed: bool) -> bool from Calendars::sync_events. Completeness rule: a truncated delta is not complete; the drain stop belongs to webdav.rs |
| `a_first_round_with_a_refused_entry_is_not_complete` | fake `FakeServer` (`webdav::tests::cutting`, `refusing`) | U | calendar::into_event_delta. Same rule: a delta holding an unreadable row is not complete |

### rust/src/calendar/caldav.rs (12 of 14)

| Test | Today | Cat | Target |
|---|---|---|---|
| `calendars_without_collection_sync_are_listed_and_fetched_again` | fake `FakeServer`, `FakeOnce` | U | extract caldav::collection_fallback(url: &Url, props: &WebdavMultistatus) -> Result<bool, BridgeError> from Webdav::sync_events; plus calendar::into_event_delta; fallback D io-webdav tests/rfc6578.rs the_fallback_enumerates_with_a_propfind_and_no_token. The app chooses the PROPFIND listing when sync-collection is not advertised, then marks the round complete; the fallback request itself is io-webdav's |
| `advertised_collection_sync_keeps_incremental_rounds` | fake `FakeServer`, `FakeOnce` | U | collection_fallback (same extraction); token carriage D io-webdav tests/rfc6578.rs incremental_sync_carries_the_request_token. The probe runs only on a token-less round, and REPORT is used when advertised; live Fastmail runs this path without asserting tokens |
| `existing_report_refusals_still_use_the_listing_fallback` | fake `FakeServer`, `FakeOnce` | P | extract client::webdav::sync_step(round: &SyncRound, cursor: Option<&str>, token: Option<&str>, fallback: bool) -> SyncStep from Webdav::sync_collection; 405/501 D io-webdav tests/rfc6578.rs an_unimplemented_report_is_told_apart_from_a_refused_request. A REPORT answered 400 (app rule, Google) or 405/501 (io-webdav UnsupportedReport) restarts as the PROPFIND listing |
| `real_http_failures_are_not_reinterpreted_as_missing_report_support` | fake `FakeServer`, `FakeOnce` | P | sync_step (same); library half D io-webdav other_failures_pass_through_as_send_errors and crate error.rs a_sync_collection_status_crosses. 401/403/404 in probe, listing, REPORT or multiget surface with their status and never trigger the fallback |
| `missing_or_mismatched_capabilities_never_become_an_empty_calendar` | fake `FakeServer`, `FakeOnce` | U | caldav::collection_fallback (extracted). The app matches the probed href, status and calendar resource type, and refuses rather than list nothing |
| `a_duplicate_uid_refusal_crosses_with_its_status` | fake `FakeServer`, `FakeOnce` | U | error::coroutine_error, add a DuplicateUid status assertion in error.rs tests; library D io-webdav tests/rfc4791.rs create_and_update_name_a_refused_duplicate_uid. Classifying the duplicate UID is io-webdav's; the app part is coroutine_error keeping DuplicateUid's status |
| `an_event_google_files_elsewhere_is_kept_under_googles_name` | fake `FakeServer`, `FakeOnce` | D | io-webdav tests/rfc4791.rs create_item_prefers_the_location_id_when_the_server_relocates and src/rfc4918.rs id_from_location_takes_the_last_segment; delete. into_created_event only copies fields; the Location id is io-webdav's, tested with absolute and path Locations |
| `an_event_filed_as_asked_is_kept_under_the_name_asked` | fake `FakeServer`, `FakeOnce` | D | io-webdav tests/rfc4791.rs create_item_uses_the_id_verbatim; E2eCalendarTest#anEventRoundTripsThroughAScratchCalendar (fastmail-caldav); delete. With no Location the name asked is kept, an io-webdav behaviour; live Fastmail creates under uid.ics |
| `a_refused_move_crosses_with_its_status` | fake `FakeServer`, `FakeOnce` | U | error::coroutine_error status assertions; library D io-webdav tests/rfc4791.rs move_item_names_a_refused_duplicate_uid. MOVE refusal classes are io-webdav's; the app part is the status reaching Java (404, 412, 409) |
| `an_entry_read_whole_keeps_the_bytes_served` | fake `FakeServer`, `FakeOnce` | U | client::webdav::served and maybe_lossy (pure, untested today); lossy decode D io-webdav src/rfc4918.rs body_text_borrows_utf8_and_replaces_invalid_sequences. App rule: a body holding U+FFFD is read again by GET and kept as base64 of the served bytes |
| `a_multiget_row_refused_is_read_alone` | fake `FakeServer`, `FakeOnce` | P | client::webdav::gone_row, is_gone, unreadable, or an extracted row_step(status: Option<u16>) -> RowStep; row status D io-webdav multiget_items_returns_a_missing_item. Refusal policy: a 404/410 row is dropped, any other row without data is read alone |
| `a_multiget_row_unreadable_alone_fails_the_read` | fake `FakeServer`, `FakeOnce` | P | extract alone_outcome(Result<Body, BridgeError>) -> Result<Option<Event>, BridgeError> over is_gone and unreadable. A row still unreadable when read alone fails the fetch rather than being retired |

### rust/src/calendar/gcal/tests.rs (28 of 32)

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_id_reaches_google_encoded_once` | fake `FakeServer` (`FakeCalendar` model) | D | io-gcal tests/paths.rs writes_every_id_as_one_encoded_segment. io-gcal encodes each path segment; the app hands raw calendar and event ids through unchanged. |
| `a_first_round_lists_in_full_and_keeps_the_token` | fake `FakeServer` (`FakeCalendar` model) | D | E2eCalendarTest#anEventRoundTripsThroughAScratchCalendar[google-gcal]; gcal::delta, gcal::entries. Full listing, delta and kept syncToken run live on Google; grouping is already pure-tested through entries. |
| `a_quiet_calendar_costs_one_listing` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::changes_plan(changes: Vec<GcalEvent>) -> ChangesPlan {bodies, vanished, series}, extracted from sync_events l.144-168, with delta. An empty change list reads nothing, gives an incomplete delta and keeps the new token. |
| `a_changed_lone_event_comes_whole_with_the_changes` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::changes_plan (extract). A changed lone event becomes a body straight from the change, with no extra read. |
| `an_instance_edit_reads_its_series_whole_by_its_uid` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::changes_plan + gcal::split_series(events, id), extracted from series_by_uid l.820-831. A changed instance names its master and iCalUID to reread; the reread splits a uid listing into master and instances. |
| `a_series_changed_in_several_parts_is_read_once` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::changes_plan (extract). A master and two instances changed together collapse into one series reread. |
| `a_cancelled_event_or_series_is_gone_unread` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::changes_plan (extract). A cancelled lone event or master is vanished; its cancelled instance triggers no reread. |
| `a_cancelled_occurrence_moves_its_series` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::changes_plan (extract). A cancelled instance rereads its series instead of vanishing it. |
| `a_series_whose_listing_lacks_its_master_reads_it_alone` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::split_series with a master-missing outcome (extract). A uid listing without the master falls back to reading the series by id. |
| `an_expired_token_starts_over` | fake `FakeServer` (`FakeCalendar` model) | P | gcal::token_listing(Result<Listed, GcalSendError>) -> Result<Option<Listed>, BridgeError>, extracted from l.135-142; detection D io-gcal tests/events.rs reports_an_expired_sync_token. An expired token answers None, so the caller relists in full; detecting it is io-gcal's job. |
| `an_occurrence_moved_alone_replaces_its_instance_alone` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::master_write(staged, base, current) -> Option<GcalEvent> + gcal::occurrence_action(master, instances, window, change) -> OccurrenceAction, extracted from update and write_occurrence. The master is left alone; the window instance found by identity is replaced under its own ETag with the merged body. |
| `an_occurrence_deleted_alone_deletes_its_instance` | fake `FakeServer` (`FakeCalendar` model) | O | new app-owned coroutine `GcalEntryUpdate` (`GcalEntry::update`): write the master with its EXDATE, then delete the instance still standing; driven by hand (`master_write`, `occurrence_action` as U). The master is rewritten with EXDATE, then the instance still standing is deleted. |
| `an_exception_reverted_is_replaced_back_with_the_series` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::occurrence_action (extract). A dropped override replaces its instance with the series values; the master is untouched. |
| `a_cancelled_instance_is_not_deleted_again` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::occurrence_action (extract). Removing an occurrence whose instance is already cancelled sends nothing. |
| `an_occurrence_google_fails_leaves_the_edit_staged` | fake `FakeServer` (`FakeCalendar` model) | P | error::parts_failure (tested: only_a_request_refused_as_such_is_refused_for_good, a_pim_refusal_is_told_by_its_status_and_never_by_a_quota) + gcal::occurrence_failure(id, err), extracted from update l.584-595. Transient or throttled occurrence failures fold to 412 through parts_failure, already unit-tested in error.rs. |
| `an_occurrence_google_refuses_for_good_refuses_the_edit` | fake `FakeServer` (`FakeCalendar` model) | P | same as above. Refusals for good fold to 422 through the same mapping. |
| `a_new_meeting_is_inserted_with_its_guests_invited` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::create_plan(ical, addresses) -> Result<CreatePlan, BridgeError>, extracted from create_entry l.391-415. An organized event with attendees is inserted with sendUpdates all and keeps its iCalUID. |
| `a_meeting_inserted_twice_is_the_event_already_there` | fake `FakeServer` (`FakeCalendar` model) | P | gcal::held_event(events: Vec<GcalEvent>) -> Option<GcalEvent>, extracted from held l.465-471, plus the 409 rule. A 409 on insert after a lost answer resolves to the live event filed under the same iCalUID. |
| `a_new_event_nobody_is_invited_to_is_imported` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::create_plan (extract). An event without guests, or someone else's meeting, is imported, which notifies nobody. |
| `every_write_of_a_meeting_the_user_organizes_tells_its_guests` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::notified (pure, no direct test) + gcal::delete_etag(if_match, current), extracted from l.531. Master, occurrence and delete writes of an organized meeting all name sendUpdates all; the delete keeps If-Match. |
| `a_meeting_whose_guests_are_all_taken_off_still_tells_them` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::notified. Notification is judged on both the staged and the held copy, so removed guests still hear. |
| `a_meeting_a_secondary_calendar_organizes_tells_its_guests` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::addresses + gcal::notified. The calendar id counts as one of the user's organizer addresses. |
| `a_write_of_an_event_without_guests_tells_nobody` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::notified + gcal::delete_etag (extract). Writes without attendees name sendUpdates none; an unguarded delete sends no If-Match. |
| `an_answer_to_someone_elses_invitation_tells_nobody` | fake `FakeServer` (`FakeCalendar` model) | U | gcal::notified (read::organized is already tested in read.rs). An attendee's reply notifies nobody; the responseStatus projection is io-gcal's. |
| `a_new_series_is_created_whole_its_guests_invited_last` | fake `FakeServer` (`FakeCalendar` model) | O | new app-owned coroutine `GcalSeriesCreate` (`GcalEntry::create_entry`): insert the master quietly without guests (import when not organized), list its instances, write the overrides quietly, then add the guests with sendUpdates all; driven by hand (`create_plan` as U). A series with overrides is inserted quietly without guests, its overrides written quietly, and guests added last with sendUpdates all. |
| `a_new_series_overriding_no_occurrence_is_refused_and_deleted` | fake `FakeServer` (`FakeCalendar` model) | O | `GcalSeriesCreate` undo: an override with no instance deletes the new series again and answers 422, any other failure 412 (`create_failure` and `occurrence::no_instance` as pure tests). An override with no instance rolls the new series back and answers 422; other failures answer 412. |
| `a_new_series_overriding_this_and_future_is_refused_unwritten` | fake `FakeServer` (`FakeCalendar` model) | U | occurrence::refuse_ranges (pure, no unit test in occurrence.rs yet). RANGE=THISANDFUTURE is refused before anything is written. |
| `a_delete_of_an_entry_already_gone_is_done` | fake `FakeServer` (`FakeCalendar` model) | P | gcal::already_deleted(read: &Result<(GcalEvent, Vec<GcalEvent>), BridgeError>) -> bool, extracted from GcalEntry::delete l.517-527. A read answering 404, 410 or a cancelled master counts the removal as done; nothing is sent. |

### rust/src/calendar/jmap/tests.rs (25 of 27)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_calendar_larger_than_a_page_is_read_page_by_page` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | client::jmap::paged (pure, no unit test; mail/jmap.rs and contact/jmap.rs use it too). Pages follow positions up to the stated total; paged already takes a page closure. |
| `a_listing_cut_short_of_its_total_is_never_complete` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | client::jmap::paged. An empty page short of the total ends incomplete, so nothing reads as deleted. |
| `a_server_stating_no_total_is_read_until_an_empty_page` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | client::jmap::paged. Without a total, an empty page ends the listing complete. |
| `a_server_ignoring_the_position_ends_the_listing_incomplete` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | client::jmap::paged + calendar::jmap::named_events(events) -> Result<Vec<Event>, BridgeError>, extracted from list_events l.192-197. A page that does not advance ends incomplete; repeated events are deduplicated by id. |
| `a_new_entry_lands_in_its_calendar_under_the_id_the_server_gives` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::create_args(calendar_id, ical, addresses) + created_id(&out) (extract); D parts: io-jmap one_event_converts_to_its_entry, calendar_event_set_writes_all_three_verbs_under_one_state. Create args set calendarIds and the id comes from created e0; the conversion and isOrigin omission are io-jmap's. |
| `an_edit_patches_only_what_it_changed` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::event_patch(current: JmapCalendarEvent, ical) -> Result<JmapCalendarEventPatch, BridgeError> (extract); diff D io-jmap an_edit_patches_only_what_it_changed. The patch diffs against the round-tripped held copy, so members only the escape hatch carries are never sent; ifInState is the state read. |
| `an_edit_changing_nothing_writes_nothing` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::event_patch (extract). An empty patch skips the set and keeps the revision read. |
| `one_occurrence_moved_sends_that_occurrence_alone` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | D | io-jmap tests/calendars.rs a_first_override_sets_the_member_whole, an_occurrence_moved_again_patches_its_override_alone, an_override_folds_into_recurrence_overrides. Override folding and per-recurrence-id patching are io-jmap's diff and conversion. |
| `one_occurrence_deleted_is_excluded_in_the_event` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | D | ical-rs tests/jscalendar.rs converts_added_and_excluded_dates_to_overrides; series.rs one_occurrence_deleted_is_an_exdate_on_the_series. EXDATE to an excluded override is ical-rs conversion; series::remove is unit-tested in series.rs. |
| `an_override_removed_is_nulled_alone` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | D | io-jmap tests/calendars.rs overrides_are_patched_one_recurrence_id_at_a_time. Nulling one override alone is io-jmap's diff. |
| `an_edit_of_an_event_that_moved_is_never_written` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::check_revision(id, current: Option<&JmapCalendarEvent>, if_match) -> Result<Option<String>, BridgeError> (extract from update_event and destroy_event). A revision differing from if_match, or an event gone, answers 412 before any set. |
| `a_write_racing_another_client_lands_nothing_and_waits` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | P | calendar::jmap::set_failure (pure); D io-jmap calendar_event_set_state_mismatch. A stateMismatch on CalendarEvent/set answers 412; parsing the error is io-jmap's. |
| `a_set_refused_for_its_state_waits` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | P | calendar::jmap::set_failure on a hand-built JmapCalendarEventSetError; D io-jmap calendar_event_set_state_mismatch. Same mapping; it drives the real coroutine through FakeServer only to build the error. |
| `a_property_the_server_refuses_is_refused_for_good` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | P | calendar::jmap::item_failure (pure, no direct test); parsing D io-jmap calendar_event_set_types_each_refusal. invalidProperties on an item maps to 422 with the property named. |
| `a_rate_limited_create_waits` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | P | calendar::jmap::item_failure. rateLimit on a created item maps to 412. |
| `a_delete_goes_under_the_state_its_check_read` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::destroy_args(id, if_match, state, announced) -> JmapCalendarEventSetArgs (extract). A guarded destroy sends ifInState as the state its check read. |
| `a_delete_of_an_event_already_gone_converges` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | P | calendar::jmap::destroy_outcome(read: Option<..>, not_destroyed: Option<&JmapCalendarEventSetItemError>) (extract). An event read as absent converges with no set; NotFound at destroy time is not exercised. |
| `a_delete_of_an_event_that_moved_is_never_sent` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::check_revision (extract). An event that moved refuses the destroy with 412. |
| `an_object_of_two_events_is_refused_for_good` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | D | io-jmap tests/calendars.rs an_object_of_two_events_is_refused. NotOneEvent is io-jmap's; the app maps it to a refusal in one call. |
| `a_new_series_is_written_as_jscalendar_2_0` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | D | io-jmap tests/calendars.rs a_series_is_written_as_a_jscalendar_2_0_object_without_its_method (two asserts to add). Version, dropped method, single recurrenceRule and organizer are io-jmap's conversion; it does not assert replyTo and sendTo absent. |
| `a_series_of_two_rules_is_refused_for_good` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | D | io-jmap tests/calendars.rs a_series_of_two_rules_is_refused. The RecurrenceRules refusal is io-jmap's; the app refuses before any set on both create and update. |
| `every_write_of_a_meeting_the_user_organizes_is_scheduled` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::scheduled(staged: Option<&str>, held: Option<&str>, addresses) -> bool (extract from the three verbs). sendSchedulingMessages is set on create, update, occurrence edits and destroy of a meeting the user organizes. |
| `a_meeting_whose_attendees_are_all_taken_off_is_scheduled` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::scheduled (extract). The held copy's attendees keep scheduling on. |
| `a_write_of_an_event_without_attendees_is_not_scheduled` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::scheduled. No attendees means no scheduling on create, update or destroy. |
| `an_answer_to_someone_elses_invitation_is_not_scheduled` | fake `FakeServer` (`FakeCalendar`, `FakeEvents` models) | U | calendar::jmap::scheduled. Someone else's meeting is never scheduled; the participationStatus patch is io-jmap's diff. |

### rust/src/calendar/msgraph/tests.rs (20 of 26)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_batched_read_builds_the_entries_the_one_by_one_read_built` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | extract msgraph::entry(master, instances) -> Result<Event, BridgeError>, shared by read_entries and fetch_series. Building master plus window exceptions into one Event must equal fetch_series; the projection is io-msgraph's |
| `a_batch_graph_could_not_serve_is_read_again_alone` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | P | extract batch_reply<T>(reply: Option<MsgraphBatchResponse>) -> BatchReply<T> {Gone, Read(T), Alone} from read_entries. Retry policy: a batched reply that is missing, failed (not 404) or unparsable is sent again alone |
| `a_hundred_and_twenty_events_ride_a_few_batches` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | client::msgraph::batched with a counting send closure, plus extracted jobs(ids, masters, today) -> Vec<(usize, Url)>. Batching policy: 20 GETs per $batch, plus one instances job per series window |
| `an_event_gone_since_the_listing_is_left_out` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | P | batch_reply (extracted). Gone policy: a 404 reply inside the batch leaves the event out |
| `a_series_deleted_between_its_read_and_its_instances_is_left_out` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | P | batch_reply plus the extracted entry assembly taking the gone flag. Gone policy: a 404 on a series' instances drops the whole entry |
| `a_window_of_several_pages_is_read_to_its_end` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | read_entries taking the page fetch as a closure, as batched takes send (owner question 2). Paging policy: each window's nextLink is followed until none is left |
| `a_batched_read_asks_what_the_single_reads_ask` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | C | io-msgraph's event get and instance-list coroutines resumed by hand one step, their first request compared with `event_url` and `instances_url`; no FakeOnce. event_url and instances_url must equal the URLs the io-msgraph get and instance-list coroutines send |
| `an_occurrence_moved_alone_patches_its_instance_alone` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | extract entry_plan(ical, current, exceptions, if_match) -> Result<EntryPlan, BridgeError> from GraphEntry::update; patch body D io-msgraph tests/events_ical.rs an_occurrence_moved_alone_sends_its_new_times. Write plan: no master patch when unchanged, one instance patch, no series re-read |
| `an_edit_of_the_series_and_one_occurrence_writes_both` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | O | new app-owned coroutine `GraphEntryUpdate` (`GraphEntry::update`): PATCH the master, GET the series again since Exchange drops its exceptions, then write the occurrence; driven by hand (`entry_plan` as U). Plan: master patched first, series re-read since Exchange drops exceptions, then the occurrence written |
| `an_occurrence_deleted_alone_deletes_its_instance` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | entry_plan plus extracted occurrence_write(master, instances, change) -> Option<InstanceWrite>; change D crate occurrence.rs an_occurrence_deleted_alone_is_one_removal. Plan: an occurrence removal deletes the instance found in its window |
| `an_exception_edited_again_is_patched_from_what_graph_holds` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | extract held_instance(master, exceptions, change) -> Option<&MsgraphEvent> from write_occurrence. The instance is found among exceptions read with the series, with no window listing |
| `an_exception_reverted_is_patched_back_to_the_series` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | held_instance; D crate occurrence.rs an_override_dropped_reverts_its_occurrence_to_the_series, io-msgraph a_reverted_occurrence_takes_the_series_fields_back. Revert is occurrence.rs's and the body io-msgraph's; the app part is targeting the held exception |
| `an_occurrence_graph_refuses_leaves_the_edit_staged` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | P | extract entry_failure(id, err: BridgeError) -> BridgeError (update's map_err) over error::parts_failure. Multi-part policy: one failed instance does not stop the others, and the edit answers 412 |
| `a_series_moved_on_graph_writes_nothing` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | D | rust/src/calendar/msgraph/tests.rs a_write_against_a_moved_event_answers_412 (in-crate); delete. check_revision answers 412 before any write, already pure-tested in this file |
| `an_occurrence_graph_refuses_for_good_refuses_the_edit` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | P | entry_failure plus parts_failure; refused_for_good D crate error.rs only_a_request_refused_as_such_is_refused_for_good. A for-good refusal of one instance refuses the edit once the others land |
| `a_refusal_beside_a_failure_keeps_the_edit_waiting` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | D | rust/src/error.rs a_pim_refusal_is_told_by_its_status_and_never_by_a_quota (parts_failure 400 plus 503); delete. parts_failure of a refusal beside a failure answering 412 is already pure-tested |
| `a_new_series_is_created_whole_its_attendees_last` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | O | new app-owned coroutine `GraphSeriesCreate` (`Msgraph::create_event`): POST the master without attendees, list its instances in the window, PATCH or DELETE the occurrences, then PATCH the attendees; driven by hand (`create_plan` over `occurrence::set_apart` and `unattended` as U). Create plan: master without attendees, then occurrences, then the invite patch |
| `a_new_series_overriding_no_occurrence_is_refused_and_deleted` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | O | `GraphSeriesCreate` undo: an override with no instance DELETEs the new master again and answers 422 (`create_failure` and `occurrence::no_instance` as pure tests). Compensation policy: an override with no instance refuses with 422 and the created master is deleted again |
| `a_new_series_overriding_this_and_future_is_refused_unwritten` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | U | occurrence::refuse_ranges (no unit test today). A THISANDFUTURE override is refused before anything is written |
| `a_delete_of_an_event_already_gone_is_done` | fake `FakeServer`, `FakeOnce` (`FakeGraph` models) | P | extract gone(err) -> bool and deleted(Result<(), BridgeError>) -> Result<(), BridgeError> from Msgraph::delete_event. Gone policy: 404/410 on the revision read or on the delete counts as deleted |

### rust/src/client/http.rs (1 of 1)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_run_walking_many_urls_of_one_server_goes_through` | fake `FakeServer` | U | extracted `Streams::open` returning Handle(0) for twelve URLs of one `net::origin`. One stream handle per origin, so twelve URLs never exhaust the pump; the keying belongs to the net module. |

### rust/src/client/jmap.rs (2 of 3)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_capability_is_served_only_with_an_account_to_use_it_in` | pure, session built by `fake::jmap_session` | U | `client::jmap::served_capabilities`, with the session built from a JSON literal in the test module. Already a pure test of served_capabilities; only its JmapSession comes from the fake.rs builder. |
| `a_cached_session_serves_until_it_ages_or_its_api_fails` | pure, session built by `fake::jmap_session` | U | `client::jmap::SessionCache::{get, put, forget}`, same fixture move. Already a pure test of SessionCache; only its sessions come from the fake.rs builder. |

### rust/src/client/net.rs (10 of 10)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_read_asking_a_timeout_is_refused_unread` | fake `Chunks`, `Pooled` hosts under the net module | U | extract `net::read_refusal(timeout: Option<Duration>) -> Option<NetError>`, checked first in serve's Read arm. NetStreams refuses a read that names its own deadline before touching the transport: a one-branch deadline policy. |
| `an_upgrade_asking_alpn_is_refused` | fake `Chunks`, `Pooled` hosts under the net module | U | extract `net::upgrade_refusal(url: &str, params: &NetTlsUpgradeParams) -> Option<NetError>`, which also covers the untested host-mismatch branch. NetStreams::upgrade checks the params itself and refuses any ALPN before asking the transport to upgrade. |
| `a_chunk_past_the_free_space_is_read_whole` | fake `Chunks`, `Pooled` hosts under the net module | D | io-free src/buffer.rs unconsumed_bytes_grow_up_to_the_limit_then_fail; tests/api.rs consumed_bytes_are_compacted_before_growing. Growing the buffer across short reads is io-free's ReadBuffers; NetStreams only passes the spare slice through. |
| `an_empty_chunk_ends_the_stream` | fake `Chunks`, `Pooled` hosts under the net module | D | io-free tests/api.rs read_until_fails_at_eof. A zero-length read ending read_until with Eof is io-free behaviour, not the net module's. |
| `a_transport_failure_reaches_the_coroutine_whole` | fake `Chunks`, `Pooled` hosts under the net module | U | `error::host_failure` on `NetError::failed(BridgeError { message, status, .. })`. Checks that a BridgeError survives NetError::failed and is found again by host_failure; host_failure has no pure test today. |
| `a_stream_left_out_of_step_is_reset_before_it_opens_again` | fake `Chunks`, `Pooled` hosts under the net module | P | extract a Wire-free `net::Streams::reopen(&mut self, url: &str, throttled: bool, out_of_step: bool) -> (Handle, Option<String>)` that returns the URL to close. Reopen policy: an origin left out of step has its connection dropped before reuse. The out-of-step mark itself is io-free's. |
| `a_stream_in_step_opens_again_on_its_connection` | fake `Chunks`, `Pooled` hosts under the net module | P | `Streams::reopen` with out_of_step false returns None. Same reopen decision on the in-step branch: the transport's connection is kept. |
| `a_whole_answer_past_the_read_limit_is_read_through` | fake `Chunks`, `Pooled` hosts under the net module | U | extract `Streams::hand(&mut self, handle: Handle, read: StreamRead, into: &mut [u8]) -> usize`, carry first. Carry logic: a whole answer larger than the buffer is handed out in slices, the rest served first on later reads. |
| `a_stream_opened_again_drops_what_it_carried` | fake `Chunks`, `Pooled` hosts under the net module | P | `Streams::reopen`, then `Streams::hand` sees an empty carry. Reopening an origin forgets the unread carried bytes of the previous answer. |
| `the_catalogue_draws_random_bytes` | fake `Chunks`, `Pooled` hosts under the net module | D | io-random-std tests/random.rs a_coroutine_is_answered_by_the_host. Under cfg(test) the catalogue's random module is the RandomCounted seam, so this tests the seam; io-random-std tests the real module. |

### rust/src/client/throttle.rs (21 of 37)

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_answer_with_an_overflowing_chunk_passes_through_unsettled` | fake `Scripted` host | P | extract `throttle::classify(bytes: &[u8], ended: bool, now: Timestamp) -> Classified` (More, Passed, Throttled(Refusal)); existing `Follow::of` gives Unknown. A 429 with broken chunked framing passes untouched and is never settled. |
| `a_rate_or_quota_refusal_handed_back_is_limited` | fake `Scripted` host | P | extract `throttle::limited(status: u16, body: &[u8]) -> bool`, plus `verdict` giving up at MAX_RETRIES. The limited flag: set for a minute quota given up on and for a daily quota, not for a plain 403. |
| `a_minute_quota_refusal_waits_for_the_next_minute_then_succeeds` | fake `Scripted` host | P | extract `throttle::verdict(refusal: &Refusal, request: &[u8], paced: bool, retries: u32, waited: Duration, now: Timestamp, jitter: f64) -> Verdict` (Wait(Duration) or Hand). Off Gmail, a minute quota waits until the next minute plus jitter. |
| `a_gmail_minute_quota_refusal_backs_off_seconds_more_each_time` | fake `Scripted` host | P | `throttle::verdict` with paced true. A paced Gmail minute quota backs off by minute_pause(retries + 1), never to the next minute. |
| `a_minute_quota_refusal_past_its_budget_is_the_answer` | fake `Scripted` host | P | `throttle::verdict` with waited set. A second wait to the minute exceeds QUOTA_WAIT_BUDGET, so the refusal is handed back. |
| `a_concurrency_refusal_is_retried_within_a_second` | fake `Scripted` host | P | `throttle::verdict` (Burst, retry_after None). A Burst refusal with no Retry-After takes the jittered exponential back-off. |
| `a_user_rate_refusal_waits_until_the_instant_it_names` | fake `Scripted` host | P | `throttle::classify` (fills Refusal.retry_after), then `verdict`. The instant Gmail names after "Retry after" in the body becomes the wait. |
| `a_retry_after_on_a_429_is_taken_as_named` | fake `Scripted` host | P | `throttle::classify`, then `verdict`. The Retry-After header's seconds become the wait as named. |
| `a_reused_connection_ended_before_its_answer_sends_the_request_again` | fake `Scripted` host | P | extract `throttle::lost(exchange: &Exchange, lost: Option<&BridgeError>) -> Lost` (Resend, Fail, End). An idempotent request on a reused connection that ended unanswered is resent once on a new connection. |
| `a_reused_connection_reset_before_its_answer_sends_the_request_again` | fake `Scripted` host | P | `throttle::lost` with a non-timeout error. The same resend when the reused connection is reset before any answer byte. |
| `a_request_is_sent_again_once_only_idempotent_and_reused` | fake `Scripted` host | P | `throttle::lost` over reused, resent and the method. No resend for a POST, for a fresh connection, or after a second loss. |
| `a_read_timeout_is_not_a_lost_connection` | fake `Scripted` host | P | `throttle::lost` with a SocketTimeoutException error. A timed-out read fails without a resend, since the server may still apply the request. |
| `a_request_written_whole_is_sent` | fake `Scripted` host | P | extract `Exchange::write(&mut self, url: &str, bytes: &[u8]) -> bool` (true means begin) and `Exchange::await_answer(&mut self)`; assert `sent`. Exchange record: sent() turns true once the answer is awaited and resets on a new request. |
| `only_an_idempotent_request_is_sent_again_after_a_503` | fake `Scripted` host | P | `throttle::verdict` (the request bytes decide idempotence). A 503 to a POST is handed back unsent; a GET waits and goes again. |
| `a_stop_cuts_a_throttled_wait_short` | fake `Scripted` host | P | extract the wait outcome: `throttle::after_wait(slept: Result<(), BridgeError>, refusal: &[u8]) -> Hand`, or the `Exchange::step` machine of question Q3. A stop during a throttled wait hands back the 503 unsent; the JVM ThrottleStopTest covers it only over a loopback TLS server, itself a fake. |
| `a_post_refused_by_a_429_is_sent_again` | fake `Scripted` host | P | `throttle::verdict`. A 429 refuses before any work, so a POST waits and is resent. |
| `an_answer_is_settled_once_read_to_its_end` | fake `Scripted` host | P | existing `Follow::of`/`Follow::feed` (Length to Ended); extracted `Exchange::write`. Settle policy: a Content-Length answer settles at its last byte, and the next write begins a new request. |
| `a_chunked_answer_is_settled_at_its_last_chunk` | fake `Scripted` host | P | existing `Follow::feed` over `Follow::Chunked`. A chunked answer settles only after its zero chunk and trailer, fed in four pieces. |
| `an_answer_whose_end_cannot_be_told_is_never_settled` | fake `Scripted` host | P | existing `Follow::of` (Unknown), `Follow::feed` (Excess). Connection-close or unframed answers stay Unknown; bytes past the end drop the connection. |
| `a_throttled_answer_given_up_on_is_settled` | fake `Scripted` host | P | `throttle::verdict` (Hand at MAX_RETRIES); existing `Follow::of` on the refusal bytes (Ended). A 503 handed back after MAX_RETRIES is still followed and settled. |
| `a_stop_cuts_a_pacing_wait_short_unsent` | fake `Scripted` host | P | extract `Exchange::abandon(&mut self)`, called on a failed pacing sleep; assert `sent()` is false. A stop during the Gmail pacing wait forgets the exchange, so the paced request is never told sent. |

### rust/src/client/trust/tests.rs (12 of 16)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_redirect_on_the_same_server_keeps_the_credential` | fake `Scripted` host | P | existing `HttpRedirectState::decide` (Trust(Refuse)) and `Redirects::follow`; library side io-webdav tests/rfc4918.rs follow_redirects_on_a_propfind_follows_as_the_host_decides. A same-origin hop is decided FollowWithAuth; io-webdav covers carrying the credential on that decision. |
| `a_redirect_to_plain_http_is_refused` | fake `Scripted` host | D | io-http tests/coroutine.rs redirect_follow_leaving_https_never_asks; io-webdav tests/rfc4918.rs follow_redirects_asks_a_decision_for_a_propfind. io-http never asks about, nor follows, a redirect leaving https, so the bridge's rule is never reached. |
| `a_dav_redirect_to_another_server_is_refused` | fake `Scripted` host | P | existing `HttpRedirectState::decide` (Stop, refused set) and `http::settle` returning it. Trust(Refuse) to another origin stops and records the refusal that fails the run. |
| `an_endless_redirect_stops_after_five_hops` | fake `Scripted` host | D | io-webdav tests/rfc4918.rs follow_redirects_stops_after_five_redirects. io-webdav stops at its own fifth redirect, before the bridge's MAX_REDIRECTS bound can apply. |
| `a_blob_download_follows_a_cdn_without_the_token` | fake `Scripted` host | P | existing `HttpRedirectState::decide`; library side io-jmap tests/rfc8620.rs blob_download::host_following_another_origin_without_auth_drops_the_credential. Trust(Anonymous) to another origin is decided FollowWithoutAuth; io-jmap drops the header on that decision. |
| `a_blob_download_keeps_the_token_on_its_origin_only` | fake `Scripted` host | P | existing `Redirects::follow` and `Redirects::credentialed`; library side io-jmap blob_download::a_dropped_credential_stays_dropped. A chain that left the origin stays without the credential when it comes back. |
| `an_endless_download_redirect_stops_after_five_hops` | fake `Scripted` host | D | io-jmap tests/rfc8620.rs blob_download::redirects_bounded_whatever_the_host_decides. io-jmap bounds a download to five redirects whatever the host decides. |
| `a_blob_download_is_not_followed_to_plain_http` | fake `Scripted` host | D | io-jmap tests/rfc8620.rs blob_download::a_redirect_leaving_https_is_refused_unasked. io-jmap refuses a redirect leaving https without asking the host. |
| `a_jmap_session_redirect_to_another_server_is_refused` | fake `Scripted` host | P | existing `HttpRedirectState::decide`; can merge with the DAV row. The same Trust(Refuse) decision as the DAV case, on the session fetch. |
| `oauth_metadata_is_the_issuers_own` | fake `Scripted` host | D | io-pim-discovery tests/mechanisms.rs metadata_is_used_only_when_it_names_the_issuer_asked, metadata_naming_a_cleartext_endpoint_is_refused. The issuer-mismatch and cleartext-endpoint refusals are io-pim-discovery's; only the OpenID fallback try is the app's. |
| `oauth_metadata_is_not_fetched_in_clear` | fake `Scripted` host | U | extract `oauth::require_https_issuer(issuer: &Url) -> Result<(), BridgeError>` from oauth_server_metadata. The app's own early refusal of a non-https issuer, stricter than require_https because loopback is refused too. |
| `a_dav_listing_that_is_not_whole_is_refused` | fake `Scripted` host | D | io-webdav src/rfc4918/typed.rs parse_multistatus_as_fails_on_a_body_that_is_not_a_whole_multistatus; tests/rfc6352.rs list_cards_maps_address_data_entries. Cut, HTML and empty bodies fail io-webdav's multistatus parse; the whole listing is its card-list mapping. |

### rust/src/client/webdav.rs (2 of 2)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_drain_keeps_the_rows_it_could_not_read` | fake `FakeServer` (`cutting`, `refusing`) | P | extract `webdav::drain_page(delta: &mut WebdavSyncDelta, page: WebdavSyncDelta, token: Option<&str>, rounds: usize) -> Drain` (Done or Next(String)); library side io-webdav tests/rfc6578.rs initial_sync_sorts_the_delta_rows. The drain gathers each page's unreadable rows; io-webdav already reports them per page. |
| `a_drain_cut_short_with_no_token_stops_and_says_so` | fake `FakeServer` (`cutting`, `refusing`) | P | same `drain_page` (stalled and MAX_SYNC_ROUNDS branches). Stall rule: a truncated page with no new token ends the drain, marked truncated under the last token. |

### rust/src/contact.rs (2 of 2)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_first_round_cut_short_is_not_complete` | fake `FakeServer` (`webdav::tests::cutting`, `refusing`) | U | `contact::into_card_delta` (pure) plus a `round_complete(cursor, dav, delta)` extracted from `Contacts::sync_cards` l.266-277, the twin of calendar.rs. A truncated first round is not complete, so no card is retired by absence; the drain stop belongs to client/webdav.rs. |
| `a_first_round_with_a_refused_card_is_not_complete` | fake `FakeServer` (`webdav::tests::cutting`, `refusing`) | U | `contact::into_card_delta`. A first round holding a refused (403) row is not complete, so the refused card is not retired. |

### rust/src/contact/carddav.rs (8 of 8)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_card_google_files_elsewhere_is_kept_under_googles_name` | fake `FakeServer`, `FakeOnce` | D | io-webdav tests/rfc6352.rs create_card_prefers_the_location_id_when_the_server_relocates. io-webdav already asserts the PUT goes under the asked name and the id comes from Location; into_created_card only copies it. |
| `a_card_filed_as_asked_is_kept_under_the_name_asked` | fake `FakeServer`, `FakeOnce` | D | io-webdav tests/rfc6352.rs create_card_uses_the_id_verbatim. With no Location the id falls back to the asked name verbatim, no extension added, as the library test asserts. |
| `a_card_read_whole_keeps_the_bytes_served` | fake `FakeServer`, `FakeOnce` | U | client::webdav::served and maybe_lossy, plus a pure merge of the GET read into the card, extracted from Webdav::multiget_cards. A lossy multiget body is read again by GET and its bytes kept as base64; both steps are pure decisions. |
| `a_multiget_row_refused_is_read_alone` | fake `FakeServer`, `FakeOnce` | P | extract from Webdav::multiget_cards: fn alone_rows(&[WebdavUnreadableEntry]) -> Vec<&str> (gone_row) and fn alone_read(Result<Card, BridgeError>) -> Result<Option<Card>, BridgeError> (is_gone, unreadable). Choosing which unreadable rows to read alone (not 404/410) and placing the lone read is app logic over a parsed multistatus. |
| `a_multiget_row_unreadable_alone_fails_the_read` | fake `FakeServer`, `FakeOnce` | P | alone_read (extracted, as above). A lone read failing with a status that is not gone must fail the fetch; that is the alone_read decision. |
| `a_card_write_lost_on_a_reused_connection_is_sent_again_once` | fake `FakeServer`, `FakeOnce` | P | client::throttle::resendable(&Exchange) -> bool (exists, pure, private), tested on a reused PUT exchange. Transport resend of an idempotent PUT on a reused connection; client/throttle.rs scripted tests already cover the same policy. |
| `a_card_write_lost_on_a_fresh_connection_is_not_sent_again` | fake `FakeServer`, `FakeOnce` | P | client::throttle::resendable with reused false. Same policy from the fresh side: an answer lost on a new connection is final. |
| `a_member_named_on_another_origin_is_read_on_the_configured_one` | fake `FakeServer`, `FakeOnce` | U | contact::into_card_delta and client::webdav::href_resource (both exist, pure). Absolute hrefs on other origins become bare resource names, which read_card then joins to the configured collection URL. |

### rust/src/contact/gpeople.rs (14 of 15)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_full_round_walks_the_account_a_thousand_a_page` | fake `FakeServer` (`FakePeople` model) | U | extract from Gpeople::sync_cards: fn sync_params(sync_token, page_token) -> GpeopleConnectionListParams and fn fold_page(&mut CardDelta, GpeopleConnectionListResponse) -> Option<String>. Pages of 1,000, persons folded into cards, token prefixed with v2: is app mapping over parsed pages. |
| `a_delta_round_sends_the_token_alone` | fake `FakeServer` (`FakePeople` model) | U | extract fn people_sync_token(Option<&str>) -> Result<Option<&str>, StartOver>; fold_page. The v2: shape is stripped off the cursor and deleted persons go to vanished: a pure cursor parse plus the page fold. |
| `a_token_of_another_shape_starts_over_unsent` | fake `FakeServer` (`FakePeople` model) | U | people_sync_token (extracted from Gpeople::sync_cards). A cursor without the v2: prefix answers None before any request; that is a pure cursor parse. |
| `an_expired_token_starts_over` | fake `FakeServer` (`FakePeople` model) | D | io-gpeople tests/coroutines.rs an_expired_sync_token_is_told_by_its_code. is_sync_token_expired already recognises both expiry forms (400 EXPIRED_SYNC_TOKEN and 410); the app adds one match arm. |
| `another_refusal_fails_the_round` | fake `FakeServer` (`FakePeople` model) | U | add a GpeopleSendError::Api case to src/error.rs a_status_the_failure_carries_itself_still_crosses. The not-expired half is covered by the library test above; the 400 status crossing coroutine_error for GpeopleSendError is tested nowhere. |
| `a_body_read_goes_two_hundred_to_a_batch` | fake `FakeServer` (`FakePeople` model) | U | extract from Gpeople::read_cards: fn batch_cards(&[String], Vec<GpeoplePersonResponse>) -> Result<Vec<Card>, BridgeError>. Chunks of 200, input order kept, NOT_FOUND left out: mapping batchGet responses onto cards. |
| `a_body_read_fails_on_anything_but_not_found` | fake `FakeServer` (`FakePeople` model) | U | batch_cards (extracted). A personless response other than 404 or code 5 fails the whole read; same mapping. |
| `a_listing_etag_is_read_again_and_the_edit_sent_under_it` | fake `FakeServer` (`FakePeople` model) | P | extract fn after_refusal(&BridgeError, last: bool) -> Refusal { Reread, Conflict, Fail } over is_stale_etag. A stale-etag refusal triggers one reread and one resend: a retry policy of the update loop. |
| `an_edit_made_elsewhere_since_the_base_is_never_written_over` | fake `FakeServer` (`FakePeople` model) | U | contact::gpeople::merged_fields (exists, pure). A field changed both remotely and locally since the base is a 412 conflict: merged_fields answers None. |
| `an_update_with_no_etag_is_guarded_by_its_read` | fake `FakeServer` (`FakePeople` model) | U | merged_fields; fn update_plan(read, edit, base, changed, etag) -> Result<UpdatePlan, BridgeError>, extracted from the Gpeople::update_card loop body. With no etag, the three-way merge on the read rejects before any PATCH is sent. |
| `an_edit_elsewhere_of_another_field_merges` | fake `FakeServer` (`FakePeople` model) | U | merged_fields. A remote phone edit and a local name edit merge, and only the name is masked. |
| `an_update_keeps_the_organizations_the_card_cannot_hold` | fake `FakeServer` (`FakePeople` model) | D | io-gpeople tests/vcard.rs an_update_keeps_the_sub_fields_the_vcard_cannot_show and an_unedited_vcard_erases_nothing_under_the_widest_mask. Masked organizations keep their location and second entry, and the HTML biography stays: merge_unprojected is already tested exactly so. |
| `an_update_with_no_base_keeps_what_the_card_cannot_hold` | fake `FakeServer` (`FakePeople` model) | U | update_plan (extracted from Gpeople::update_card). With no base, the app masks only the fields where its read differs from the edit, an app decision taken before the library merge. |
| `an_edit_the_server_holds_already_is_not_sent_again` | fake `FakeServer` (`FakePeople` model) | U | merged_fields; update_plan. After the refused PATCH, a read that already holds the edit masks nothing and the read is returned. |

### rust/src/contact/jmap.rs (7 of 7)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_first_round_reads_the_state_then_every_card_a_page_at_a_time` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | O | new app-owned coroutine `JmapCardRound` (`JmapCalls::card_delta`, first round): read the state first, then ContactCard/query a page at a time to the total, then ContactCard/get in chunks; driven by hand (`client::jmap::paged` as U). Paging to the total is the app's; paged is already a pure function over a page closure. |
| `a_delta_reads_its_changed_cards_a_chunk_at_a_time` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | U | extract from JmapCalls::card_delta: fn fold_changes(&mut BTreeSet<String>, &mut BTreeSet<String>, JmapChangesOutput) -> Option<String> and the chunking. Folding changes pages, a destroy winning over a create, and chunking the gets by limit are pure over parsed changes. |
| `a_state_the_server_cannot_compute_from_asks_for_a_first_round` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | P | extract fn changes_outcome(Result<JmapChangesOutput, JmapContactCardChangesError>) -> Result<Option<JmapChangesOutput>, BridgeError> from Jmap::run_changes. Mapping cannotCalculateChanges to None is the app's own match in run_changes. |
| `a_card_refused_as_it_stands_is_told_refused` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | U | contact::jmap::refuses (exists, pure); extract fn set_outcomes(refs, &JmapContactCardSetOutput) -> Vec<PushOutcome> from Jmap::push_cards. invalidProperties is refused and overQuota is not: refuses plus the outcome mapping over a parsed set output. |
| `a_card_edited_on_the_server_since_the_listing_is_not_written_over` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | U | extract from Jmap::push_cards fn guard(ids, Option<&(BTreeSet<String>, String)>) -> (kept, rejected, if_in_state). Updates named in the changes since their listing are rejected and ifInState takes the end state: a pure guard decision. |
| `an_update_the_account_moved_past_before_the_set_is_not_written` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | P | extract fn mismatched(refs, state) -> Vec<PushOutcome>; parse covered by io-jmap tests/rfc8620.rs set method_error_returns_method_error. On stateMismatch, every change of the set is rejected (not refused); the parse itself is already tested in io-jmap. |
| `an_update_nothing_proves_unchanged_is_not_written` | fake `FakeServer` (`FakeBook`, `FakeAccount` models) | U | guard (extracted). No since, or a state the server cannot compute from, rejects the update without sending it: the same guard. |

### rust/src/contact/msgraph.rs (12 of 13)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_batched_read_builds_the_cards_the_one_by_one_read_built` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | U | client::msgraph::batched (exists, pure over a send closure); graph_card. Out-of-order replies land on their URLs and bodies map to the same cards: batched over a closure, then graph_card. |
| `a_batch_graph_could_not_serve_is_read_again_alone` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | P | extract fn batch_reply(Option<MsgraphBatchResponse>) -> BatchRead { Gone, Read(MsgraphContact), Alone } from Msgraph::read_cards. A 429 inner reply is read alone: this is the per-reply decision inside read_cards. |
| `only_the_requests_the_batch_refused_are_read_again` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | P | batch_reply (extracted). Only the 429, 503 and 500 inner replies go alone; the others parse. |
| `a_hundred_and_twenty_changed_contacts_ride_six_batches` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | U | client::msgraph::batched. Twenty URLs per batch is batched's own chunking, checkable by counting closure calls. |
| `a_contact_gone_since_the_delta_is_left_out` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | P | batch_reply (extracted). An inner 404 is left out with no lone read. |
| `a_contact_gone_before_its_lone_read_is_left_out` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | P | client::msgraph::alone (exists, pure). A lone read answering 404 gives None. |
| `any_other_failure_of_a_lone_read_fails_the_read` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | P | client::msgraph::alone. Any other lone-read failure fails the read and keeps its status. |
| `a_batched_read_asks_what_the_single_read_asks` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | C | io-msgraph `msgraph_contact_get` resumed by hand one step, its first request compared with `contact::msgraph::contact_url` and `client::msgraph::relative`. contact_url must equal the single read's target; get that target by resuming msgraph_contact_get by hand, with no host. |
| `a_contact_folder_below_the_top_level_is_listed` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | U | extract from Msgraph::list_addressbooks a walk over a closure that lists one parent's folders (same pattern as batched). The breadth-first walk of child folders and the book naming are app logic over parsed folder pages. |
| `a_batched_change_refused_as_it_stands_is_told_refused` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | U | extract fn batch_outcome(&PushChange, GraphBatchReply) -> PushOutcome from Msgraph::push_cards. Each inner status maps to an outcome through graph_refuses, pure over a parsed batch reply. |
| `a_contact_edited_on_the_server_since_the_listing_is_not_written_over` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | U | extract fn stale(&[PushChange], &BTreeMap<String, Option<String>>) -> BTreeMap<usize, String> from Msgraph::stale_updates. An update whose held changeKey differs from the one it was read at is rejected before the batch: a pure comparison. |
| `a_lone_update_over_a_moved_change_key_is_never_sent` | fake `FakeServer`, `FakeOnce` (`FakeGraph` model) | U | extract fn moved(held: Option<&str>, read: Option<&str>) -> bool from Msgraph::update_card. update_card refuses with 412 when the held changeKey differs from the one read, or none was given. |

### rust/src/mail/gmail/tests.rs (12 of 20)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_batched_read_equals_a_single_read` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | D | io-gmail tests/batch.rs `reads_every_answer`; android gmail/tests.rs `a_metadata_read_becomes_a_decoded_envelope`. Batch part parsing is io-gmail's; the envelope mapping is already pinned by a pure test |
| `an_inner_answer_is_read_gone_busy_minute_daily_or_failed` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | U | `mail::gmail::inner` over hand-built `GmailBatchResponseError` (Api with method GET, Missing). App classification of batch inner answers into read, gone, busy, minute, daily, failed |
| `reads_ride_batches_of_ten_the_refused_put_back_into_the_next` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | P | extract from `Gmail::read_all` a pure `ReadQueue { next() -> Next{Alone(id)/Batch(ids)/Pause(d)}, answer(id, Inner) -> Result<Option<Taken>, BridgeError> }`. Requeue of refused reads at the head of the next batch, with a busy pause |
| `minute_refusals_back_off_more_each_time_and_a_daily_one_stops` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | P | same `ReadQueue::answer` (`minute_pause` already pure). Minute backoff counting across a run and daily stop are retry policy |
| `a_message_refused_without_end_fails_the_read` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | P | same `ReadQueue::answer`. The `MAX_TRIES` cap on refused reads is retry policy |
| `raw_batches_hold_about_eight_megabytes_and_a_large_message_goes_alone` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | U | extract `gmail::next_cut(queue, size: impl Fn(&str)->u64) -> Cut{Alone(id), Batch(n)}`. Batch cut by count, `RAW_BATCH_BYTES` and `ALONE_BYTES` is an app decision |
| `a_raw_read_writes_the_bytes_with_their_labels_and_reception` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | U | `mail::gmail::written` (tempdir only); Minimal-then-Raw order stays orchestration. Mapping of a raw message to file, labels, flags, reception and Date summary |
| `a_raw_read_names_a_message_gone_apart_from_the_read` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | U | `mail::gmail::inner` plus the `Gmail::sources` split extracted as a fold. 404 maps to Gone, sorted into `Sources::gone` |
| `a_write_on_a_message_gone_converges` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | P | `error::converged`, `error::coroutine_error` on `GmailSendError::Api` 404. 404 becomes None for writes; nothing unit-tests `converged` today |
| `a_write_failing_otherwise_still_fails` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | P | `error::converged`. `converged` passes non-404 failures and successes through |
| `a_move_or_copy_naming_sent_or_drafts_is_refused_unsent` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | U | `mail::gmail::relocation` (Refused arm) plus extract `copy_refusal(to) -> Option<BridgeError>` from `copy_message`. Fixed labels refused before any request; a pure decision |
| `a_removal_from_sent_or_drafts_is_a_trash` | fake `FakeServer`, `FakeOnce` (`FakeBatcher` model) | U | extract `gmail::detachment(from) -> GmailDetachment{Trash, Untrash, Modify}` from `detach_message`; `relocation(SENT, TRASH)` already pure. Detach from SENT or DRAFT dispatches to trash |

### rust/src/mail/gmail_step/tests.rs (9 of 9)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_first_step_reads_fifty_once_and_lands_them_in_every_label` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | extract `gmail_step::take_fresh(fresh, ids, held, count) -> bool`; landing covered by E2eMailStepTest#aGmailMessageUnderTwoLabelsIsReadOnceAndFiledInBoth. Step is a set difference over held ids; multi-label landing is the harness mirroring Java |
| `a_step_takes_the_ids_not_held_whatever_their_dates` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | `take_fresh`. Ids not held are taken whatever their date; an app decision |
| `the_last_step_says_the_account_is_exhausted` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | `take_fresh` plus the page-loop end condition. `exhausted` when no next page and the step is short |
| `spam_and_trash_are_never_stepped_and_a_label_view_steps_its_label` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | extract `gmail::list_params(label, since, token) -> GmailMessageListParams` from `list_page`. `includeSpamTrash` and `labelIds` choice is the app's; actual exclusion is Gmail's |
| `archiving_and_labelling_move_placements` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | extract `gmail_step::project(history, read, label, scope) -> MailPage` from `Gmail::delta`; label-off covered live by aGmailMessageUnderTwoLabels... Delta projection: member while it belongs to the label, else vanished |
| `a_trashed_mail_leaves_its_labels_and_a_deleted_one_goes_unread` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | `project`; parts already in gmail/tests.rs `a_history_names_each_move_once_and_reads_no_deleted_message`, `trash_and_spam_take_a_message_out_of_its_other_labels`. Deleted ids vanish unread; a trashed message is in trash alone |
| `an_expired_history_lists_a_labels_ids_by_their_markers_alone` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | extract `round_since(&MailRequest) -> Option<i64>` and `round_page(ids, marks, next, cursor, start)` from `Gmail::round`; io-gmail `tells_expired_history_cursor`. Round floor, marker naming, checkpoint and narrowed enumeration are app decisions; 404 parse is io-gmail's |
| `two_threads_on_one_run_read_each_moved_mail_once` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | refactor `GmailRun` to take fetch closures as `JmapRun::delta` does: `history(start, fetch)`, `envelopes(ids, after, read: impl FnMut(&[String]) -> ...)`; thread test, no network. Pool-run sharing: one history and one read per id across workers |
| `a_move_pushed_in_a_pass_lands_in_the_target_listed_after_it` | fake `FakeServer` (`FakeGmail` model, `Harness`) | U | refactored `GmailRun` as above (mirror of jmap_step `a_move_the_run_pushed_reads_the_changes_again`). `GmailRun::refiled` bumps the epoch so a later mailbox replays history |

### rust/src/mail/imap/tests.rs (34 of 40)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_sorted_floor_is_the_fiftieth_by_date_whatever_the_uids` | fake `Scripted` IMAP host | O | new app-owned coroutine `ImapFloor`, sorted branch (`ImapSession::sorted_floor`): UID SORT (REVERSE DATE) over a SENTSINCE/SENTBEFORE window (`sort_criteria` as U), FETCH the header fields of the 50th, widen the window; driven by hand. The SORT window walk and its SENTSINCE/SENTBEFORE days are app decisions over parsed UIDs and headers. |
| `a_mailbox_the_server_refuses_to_open_is_told_from_a_failure` | fake `Scripted` IMAP host | U | extract `examine_failure(&ImapClientError) -> BridgeError` from ImapSession::examine (parse: io-imap tests/rfc3501.rs examine::tagged_no_returns_no_error, bye_returns_bye_error). Maps an EXAMINE NO to status 404 and a BYE to none; io-imap tests the parse. |
| `a_sorted_floor_widens_its_window_and_reads_no_header_twice` | fake `Scripted` IMAP host | O | `ImapFloor` sorted branch: each widening asks one more window and fetches no header the session cache holds (the cache handed in); driven by hand. Window widening and header reuse between floor and round are app decisions over parsed data and the Cache. |
| `without_sort_the_floor_is_the_fiftieth_by_date_among_the_newest_uids` | fake `Scripted` IMAP host | O | `ImapFloor` sampled branch (`ImapSession::sampled_floor`): UID SEARCH ALL, FETCH header fields and INTERNALDATE of the newest UIDs a chunk at a time, the 50th by date; driven by hand. The sampled order statistic over the newest UIDs is the app's; the server only answers SEARCH ALL and header fetches. |
| `a_header_fetch_refused_for_a_gone_message_reads_the_others` | fake `Scripted` IMAP host | P | extract `split_refused(uids: &[u32]) -> Option<(&[u32], &[u32])>` from fetch_header_fields. A NO on a header fetch triggers a halving retry, a failure policy over the UID set. |
| `without_sort_a_settled_sample_reads_two_chunks` | fake `Scripted` IMAP host | U | extract `settled(floor: &Floor, newer: bool, received: &[Timestamp]) -> bool` from sampled_floor. When a sample settles is a pure rule over offered dates and INTERNALDATEs. |
| `without_sort_imported_mail_among_the_newest_uids_widens_the_sample` | fake `Scripted` IMAP host | O | `ImapFloor` sampled branch: the sample doubles until `settled` (U) holds; driven by hand. Doubling the sample until it settles is the app's walk over parsed headers. |
| `without_sort_imports_appended_in_date_order_floor_this_autumn` | fake `Scripted` IMAP host | O | `ImapFloor` checked branch (`checked_floor`, `floor_day`): UID SEARCH SENTSINCE per day, bisecting the day; driven by hand. The checked floor and its day bisection are app decisions over UID counts per SENTSINCE day. |
| `without_sort_a_sample_is_bounded` | fake `Scripted` IMAP host | O | `ImapFloor` sampled branch: stops after SAMPLE_WIDENINGS widenings; driven by hand. The SAMPLE_WIDENINGS cap is an app bound over parsed data. |
| `a_search_is_cached_until_the_mailbox_moves` | fake `Scripted` IMAP host | U | ImapState::observe and ImapState::cache_of, no extraction needed. Whether searches and headers survive an EXAMINE is ImapState::observe over hand-built ExamineData. |
| `a_narrowed_round_hands_every_uid_on_its_last_page` | fake `Scripted` IMAP host | U | extract `owes_enumeration(scope, next, exists)` from round_page. Whether a page is narrowed and owes the full UID enumeration depends on scope, next cursor and EXISTS. |
| `a_roster_that_skipped_a_line_is_refused` | fake `Scripted` IMAP host | U | mail::imap::whole (skip: io-imap tests/rfc3501.rs list::skipped_row_is_returned_beside_the_rows). Refusing an output with skipped responses is whole(); io-imap tests the skip itself. |
| `a_round_whose_search_skipped_a_line_is_refused` | fake `Scripted` IMAP host | U | mail::imap::whole. The same refusal rule over a SEARCH output with a skipped line. |
| `a_header_line_unread_is_not_a_message_gone` | fake `Scripted` IMAP host | U | extract `unread_check(asked, read, skipped)` from fetch_header_fields, with taken_fetch (coroutine: io-imap tests/messages.rs fetch::fetch_returns_partial_lines_and_alerts). Failing only when a skipped line could hide an asked UID is an app rule over asked, read and skipped. |
| `a_size_line_unread_is_not_a_message_gone` | fake `Scripted` IMAP host | U | same extracted check, plus `sizes_of(Fetched)` extracted from ImapSession::sizes. The same rule in sizes(), plus a UID with no size read as gone. |
| `a_mailbox_opened_without_its_count_is_not_empty` | fake `Scripted` IMAP host | U | extract `examined(output) -> Result<ExamineData, BridgeError>` from ImapSession::examine. An EXAMINE with a skipped line and no EXISTS is refused, a rule over ImapCommandOutput. |
| `a_delta_that_skipped_a_line_keeps_its_checkpoint` | fake `Scripted` IMAP host | U | extract `delta_of(output, validity, modseq) -> Option<Delta>` from select_qresync. Keeping the checkpoint when QRESYNC lines were skipped or partial is a decision over the parsed select output. |
| `qresync_not_named_enabled_is_not_used` | fake `Scripted` IMAP host | U | extract `qresync_kept(enable result) -> bool` around names_qresync (parse: io-imap tests/extensions.rs enable::success_without_enabled_returns_none). Dropping QRESYNC unless ENABLED names it is names_qresync plus a retain; io-imap tests the ENABLE parse. |
| `qresync_named_enabled_is_used` | fake `Scripted` IMAP host | U | mail::imap::names_qresync. A QRESYNC in an ENABLED answer, matched in any case, is names_qresync. |
| `a_member_is_named_by_its_header_not_its_uid` | fake `Scripted` IMAP host | D | rust/src/mail/listing.rs a_member_is_named_by_its_message_id_never_its_handle; rust/src/mail/imap/tests.rs a_fetched_header_block_names_the_member. Naming the link id from header fields rather than the UID is already covered by the app's pure tests. |
| `bodies_stream_in_one_fetch_straight_to_files` | fake `Scripted` IMAP host | U | BodyFiles driven by hand (start/write/end on a tempdir) plus sizes_of (routing: io-imap tests/messages.rs fetch_stream_batch::streams_two_bodies_routed_by_uid). io-imap routes bodies by UID (tested); the app's part is BodyFiles writing the files and a UID with no size read as gone. |
| `a_refused_batch_is_read_one_message_after_another` | fake `Scripted` IMAP host | P | extract `refusal_of(&ImapClientError) -> Refusal` from stream_batch (coroutine: io-imap fetch_stream_batch::tagged_no_is_an_error). Falling back to one fetch per message after a NO batch is a session retry policy. |
| `a_plain_imap_url_is_refused_before_any_byte` | fake `Scripted` IMAP host | D | rust/src/client/trust/tests.rs signing_in_requires_tls. The refusal is require_tls, already unit-tested; connect calls it first. |
| `a_relocation_run_again_after_a_lost_copy_files_one_copy` | fake `Boxes` IMAP model server | P | extract `copy_owed(message_id: Option<&str>, found: &[u32]) -> bool` from ImapSession::copied. Skipping a COPY whose Message-ID the target already holds makes a rerun after a lost answer idempotent. |
| `a_copy_run_again_after_a_lost_answer_files_one_copy` | fake `Boxes` IMAP model server | P | copy_owed. The same idempotency rule, in ImapSession::copy. |
| `a_relocation_without_move_copies_a_message_the_target_lacks` | fake `Boxes` IMAP model server | O | new app-owned io-free coroutine `ImapRelocate` (`ImapSession::relocate` without MOVE): SELECT the source, FETCH its Message-ID header, EXAMINE the target and UID SEARCH HEADER MESSAGE-ID, SELECT and UID COPY unless held, SELECT, UID STORE +FLAGS (\Deleted), UID EXPUNGE under UIDPLUS; driven by hand with the server's bytes, the MOVE branch beside it. The command plan without MOVE (copy, then mark and expunge) is the app's decision; the model server only replays it. |
| `an_append_of_a_message_the_mailbox_holds_is_skipped` | fake `Boxes` IMAP model server | P | copy_owed, reused by ImapSession::append. Skipping an APPEND the mailbox already holds makes a retried staged append idempotent. |
| `a_write_refused_as_it_stands_is_told_from_one_that_may_land` | fake `Scripted` IMAP host | P | mail::imap::refuses_as_it_stands with WriteFailure::no. Which NO codes refuse a write as it stands is refuses_as_it_stands over ImapStatusError. |
| `a_batch_the_disk_fails_opens_the_connection_again` | fake `Scripted` IMAP host | P | extract `leaves_out_of_step(err) -> bool` (host_failure or left_unread) from attempt and stream_batch, plus ImapState::stale (coroutine: io-imap tests/client.rs a_failing_sink_fails_the_command_with_its_error). A sink failure marks the session out of step, so the next command reopens it. |
| `a_list_left_part_unread_opens_the_connection_again` | fake `Scripted` IMAP host | P | AnswerFailure::left_unread over hand-built ImapClientError values, ImapState::stale. A LIST failing mid-answer leaves the session stale and reopens it before the next command. |
| `a_command_a_panic_cut_off_opens_the_connection_again` | fake `Scripted` IMAP host | P | ImapState::stale over ReadBuffers marked with HostBuffers::mark_out_of_step (marking: io-free tests/app.rs a_run_over_borrowed_buffers_keeps_its_mark_on_a_panic). io-free marks borrowed buffers on a panic; the app only reads that mark in ImapState::stale. |
| `a_listing_left_part_unread_opens_the_connection_again` | fake `Scripted` IMAP host | P | AnswerFailure::left_unread, ImapState::stale. The same reopen policy after an EXAMINE, SEARCH or FETCH answer left part unread. |
| `a_write_whose_connection_died_opens_it_again` | fake `Scripted` IMAP host | P | leaves_out_of_step, plus `ImapState::reopened(&self) -> ImapState` (keeps `alone`) extracted from reopen. A wire failure on a write marks the session out of step, so the next write reopens and signs in again. |
| `a_relocation_answers_the_uid_its_copyuid_states` | fake `Boxes` IMAP model server | U | mail::imap::assigned over a hand-built ImapCopyUid (parse: io-imap tests/messages.rs copy::success_with_copyuid_returns_uids). Mapping a COPYUID code to the message's new UID is assigned(); io-imap tests the parse. |

### rust/src/mail/jmap/tests.rs (15 of 23)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_message_goes_through_drafts_to_sent_with_its_blind_copy_in_the_envelope` | fake `FakeServer` (`FakeMail` model) | O | new app-owned coroutine `JmapSend` (`JmapCalls::send`): Identity/get, Mailbox/get for the Drafts and Sent roles, upload, Email/import into Drafts, EmailSubmission/set with onSuccessUpdateEmail to Sent (onSuccessDestroyEmail with no Sent); driven by hand, the arguments themselves U on an extracted `submission_args`. Submission args (identity, envelope with Bcc, Drafts to Sent patch) built by the app |
| `an_account_with_no_sent_mailbox_keeps_no_copy` | fake `FakeServer` (`FakeMail` model) | U | `submission_args`. No Sent leads to onSuccessDestroyEmail |
| `a_wildcard_identity_sends_as_any_address_of_its_domain` | fake `FakeServer` (`FakeMail` model) | U | `mail::jmap::identity_for` (already pure). Identity choice including the `*@domain` wildcard |
| `a_sender_the_server_refuses_is_refused_for_good_and_its_draft_destroyed` | fake `FakeServer` (`FakeMail` model) | O | `JmapSend`: a submission not created is followed by Email/set destroying the draft, then answers 422; the outcome mapping itself U on an extracted `submission_outcome`. `forbiddenFrom` maps to a 422 refusal and the draft is destroyed |
| `a_rate_limit_waits_for_the_next_drain` | fake `FakeServer` (`FakeMail` model) | P | `submission_outcome`. `rateLimit` is not refused for good; the draft is still destroyed |
| `a_submission_whose_answer_never_came_keeps_its_draft` | fake `FakeServer` (`FakeMail` model) | P | extract `submission_failure(Result<Result<Out, JmapEmailSubmissionSetError>, BridgeError>, sent: bool) -> SendFailure` from `submit`. A lost answer is taken and keeps its draft: a send-uncertainty policy |
| `an_import_the_server_refuses_is_refused_for_good` | fake `FakeServer` (`FakeMail` model) | P | extract `import_refusal(JmapEmailImportItemError) -> BridgeError`. Import item error classification into refused or retryable |
| `what_no_pass_changes_is_refused_before_anything_is_written` | fake `FakeServer` (`FakeMail` model) | U | extract `send_plan(identities, mailboxes, &Composed, max_upload) -> Result<Plan, BridgeError>`. No identity, no Drafts or too large is refused before upload |
| `a_request_refused_as_a_jmap_problem_keeps_its_status` | fake `FakeServer` (`FakeMail` model) | D | io-jmap tests/rfc8620.rs `http_error_returns_status`, `problem_details_return_request_error`, `problem_outside_the_jmap_namespace_returns_status`; android error.rs `a_status_the_failure_carries_itself_still_crosses`. io-jmap parses the status; the app keeps it in `coroutine_error` |
| `a_mailboxs_every_id_is_queried_by_the_mailbox_alone` | fake `FakeServer` (`FakeMail` model) | U | `client::jmap::paged` (pure, untested) plus extract `mailbox_ids_query(mailbox_id, position, limit)`. Paging by position to the total, and the mailbox-only filter |
| `an_enumeration_stating_no_total_reads_every_page` | fake `FakeServer` (`FakeMail` model) | U | `client::jmap::paged`. With no total, paging reads on to an empty page |
| `an_enumeration_short_of_its_total_is_none` | fake `FakeServer` (`FakeMail` model) | U | `client::jmap::paged`. Short of the stated total means not whole |
| `a_roster_holding_a_mailbox_unread_is_refused` | fake `FakeServer` (`FakeMail` model) | U | `mail::jmap::parsed`. Unparsed objects refuse the whole answer |
| `a_slash_in_a_mailboxs_own_name_keys_a_collection_of_its_own` | fake `FakeServer` (`FakeMail` model) | U | extract `jmap::roster(Vec<JmapMailbox>) -> Vec<(id, path, role)>` (uses `mailbox_path`). Path escaping and roles of the roster |
| `a_band_lists_a_message_received_after_its_date` | fake `FakeServer` (`FakeMail` model) | U | extract `round_query(mailbox_id, &Scope, position, limit) -> JmapEmailQueryOptions` from `Jmap::list_page`. Round query bounded by the floor alone, no `before` |

### rust/src/mail/jmap_step/tests.rs (3 of 7)

| Test | Today | Cat | Target |
|---|---|---|---|
| `blobs_are_named_in_one_get_then_downloaded_one_by_one` | fake `FakeServer` (`FakeAccount` model) | P | extract `gone_ids(asked, emails)` and `download_failure(&BridgeError) -> Skip/Fail` from `JmapCalls::sources`. A failed download is skipped, a missing id is gone |
| `blobs_are_named_a_chunk_at_a_time` | fake `FakeServer` (`FakeAccount` model) | U | `JmapCalls::sources` with fetch closures (trivial `chunks`). Ids chunked by `maxObjectsInGet` |
| `an_expired_token_fails_the_sources` | fake `FakeServer` (`FakeAccount` model) | P | `download_failure`. A 401 download fails the read; others are skipped |

### rust/src/mail/msgraph/tests.rs (22 of 33)

| Test | Today | Cat | Target |
|---|---|---|---|
| `the_first_chunk_lands_before_any_delta_link_exists` | fake `FakeServer` (`FakeGraph` model) | U | extract `msgraph::route(&MailRequest) -> Route{Delta(link), Rejected, DeltaPage(Option<link>), Band(Ceiling)}`; engine side is io-pimdir's. `list_page` routes an uncovered round to a band, a covered one to the delta first pass |
| `widening_three_times_lists_each_band_once` | fake `FakeServer` (`FakeGraph` model) | D | io-pimdir src/sync.rs `a_connector_bound_to_no_scope_lists_the_band`, src/collection.rs `a_widening_lists_the_one_band_it_lacks`; android `a_band_filters_on_the_date_header_exactly`. The engine asks one band per widening and keeps the checkpoint; the band filter is pure-tested |
| `a_delta_drops_what_lies_out_of_scope` | fake `FakeServer` (`FakeGraph` model) | U | `mail::msgraph::changes` (pure, no direct test). Delta rows: removal vanishes, out-of-scope dropped, in-scope unnamed |
| `what_changes_before_the_delta_link_exists_is_not_lost` | fake `FakeServer` (`FakeGraph` model) | U | `msgraph::changes` with an undated row. First pass keeps an undated row in scope; absence inference is io-pimdir's |
| `the_store_holds_the_size_graph_states` | fake `FakeServer` (`FakeGraph` model) | D | android msgraph/tests.rs `the_size_is_the_expanded_mapi_size`, `a_read_by_id_expands_the_size_percent_encoded`. Size read off the expanded MAPI property, already pinned purely |
| `an_interrupted_first_pass_resumes_from_its_page` | fake `FakeServer` (`FakeGraph` model) | U | `route`; engine resume: io-pimdir src/sync.rs `an_open_round_over_the_scope_resumes_and_another_restarts`. A `delta:` cursor resumes from Graph's next link |
| `an_expired_link_makes_another_without_relisting` | fake `FakeServer` (`FakeGraph` model) | P | extract `delta_expired(status, link) -> bool` from `message_delta`, plus `route`. A 410 on a link is rejected, and a covered round walks the delta, not a band |
| `a_band_pages_through_one_second_without_loss` | fake `FakeServer` (`FakeGraph` model) | U | extract `next_ceiling(ceiling, page) -> (items, Option<Ceiling>)` from `band_page`. Ceiling with `seen` ids resumes within one second without loss |
| `a_link_or_cursor_from_before_is_refused` | fake `FakeServer` (`FakeGraph` model) | U | `route`. An unprefixed checkpoint or cursor is rejected before any request |
| `an_undated_message_survives_a_widening` | fake `FakeServer` (`FakeGraph` model) | D | io-pimdir tests/scoped_sync.rs `a_band_round_keeps_an_undated_member_it_does_not_list`, src/sync.rs `a_band_round_finds_no_undated_member_absent`. A band round inferring no deletion of undated mail is engine behaviour |
| `a_band_lists_a_message_sent_after_its_date` | fake `FakeServer` (`FakeGraph` model) | U | extract `band_of(&Scope, &Ceiling) -> Band`; `graph_summary` already pure-tested. The first band page carries no ceiling; the summary dates by the Date header |
| `a_delta_round_keeps_a_member_its_sent_date_leaves_out` | fake `FakeServer` (`FakeGraph` model) | U | extract `delta_round_page(page, scope, ids: Option<Vec<String>>) -> MailPage` from `delta_page`. A bounded delta round is narrowed and its last page enumerates folder ids |
| `a_delta_round_under_a_bound_hands_the_folders_every_id` | fake `FakeServer` (`FakeGraph` model) | U | `delta_round_page`. Narrowing and enumeration only under a bounded scope |
| `a_fresh_session_widens_and_fills_a_folder_it_never_listed` | fake `FakeServer` (`FakeGraph` model) | D | android session.rs `a_fresh_session_reads_the_roster_on_its_first_lookup`. Roster read once per session is pure-tested; the widenings repeat a D |
| `a_second_holding_more_than_a_page_goes_on_below_it` | fake `FakeServer` (`FakeGraph` model) | U | `next_ceiling` (fresh == 0 arm). A page fully seen at one second moves below it, never by offset |
| `every_read_naming_a_member_selects_its_header_fields` | fake `FakeServer` (`FakeGraph` model) | U | assert the `MESSAGE_SELECT` content plus extract `band_params(band, top)`; extract `batch_item(&MsgraphBatchResponse) -> Read/Gone/Again` from `read_messages`. Band, batch and alone reads select `internetMessageHeaders`; a failed batch item is read alone |
| `bodies_go_twenty_and_four_megabytes_a_batch_the_large_alone` | fake `FakeServer` (`FakeGraph` model) | U | extract `plan_batches(wanted) -> (VecDeque<Vec<String>>, alone)` from `read_sources`. Batching by count, `BATCH_BYTES` and `ALONE_BYTES`, sizeless read alone |
| `a_throttled_item_waits_its_retry_after_once` | fake `FakeServer` (`FakeGraph` model) | P | extract `take_answers(answers, &mut throttled) -> Taken{again, wait, alone, gone, bodies}`; parsing: io-msgraph tests/coroutines.rs `batch_response_decodes_base64_bodies_and_retry_after`. Throttled retried once after the longest Retry-After; failed skipped, undecoded alone |
| `an_expired_token_fails_the_read` | fake `FakeServer` (`FakeGraph` model) | P | extract `batch_failure(&BridgeError) -> Fail/Skip`. A 401 batch fails the read; other batch failures are skipped |
| `a_band_rounds_last_page_hands_the_folders_every_id` | fake `FakeServer` (`FakeGraph` model) | U | `next_ceiling` (no-more arm) plus extract `folder_ids_params(skip)` or reuse a `paged`-like fold. The last band page enumerates folder ids by `$skip` paging |
| `a_copy_run_again_after_a_lost_answer_files_one_copy` | fake `FakeServer` (`FakeGraph` model) | P | extract `copy_probe(to, internet_id) -> Url` (quote escaping) and `copy_needed(&MsgraphMessageListResponse) -> bool` from `holds_copy`. Copy skipped when the target holds its `internetMessageId` |
| `a_slash_in_a_folders_own_name_keys_a_collection_of_its_own` | fake `FakeServer` (`FakeGraph` model) | U | extract `graph_roster(tree, roles) -> Vec<(id, Mailbox)>` from `list_mailboxes`. Folder paths escaped by `path_segment`, roles by well-known id |

### rust/src/mail/session.rs (5 of 12)

| Test | Today | Cat | Target |
|---|---|---|---|
| `a_gmail_send_answered_200_unparsed_is_parked_uncertain` | fake `FakeServer` | P | mail::gmail::send_taken (add ParseResponse to a_send_refused_inside_the_coroutine_is_not_taken) and Refused::http. A 200 with an unparsable body is ParseResponse; send_taken reads it as taken, then Refused::http marks it uncertain. |
| `a_graph_send_cut_after_its_status_is_parked_uncertain` | fake `FakeServer` | P | mail::msgraph::send_taken and Client::sent, then Refused::http. A body cut after the status is a transport failure after a whole request, read as taken; Graph is no live target. |
| `a_jmap_submission_answered_200_unparsed_is_parked_uncertain` | fake `FakeServer` | P | extract `submission_taken(&JmapEmailSubmissionSetError) -> bool` from Jmap::submit; the upload mapping in Jmap::send. Taken for an unparsed submission answer and unsent for a lost upload are matches over JMAP errors. |
| `an_imap_batch_failing_mid_answer_opens_the_connection_again` | fake `imap::tests::Scripted` host | P | refusal_of (OutOfStep) and ImapState::stale (coroutine: io-imap fetch_stream_batch::literal_over_declared_size_fails). A literal past its bound leaves the answer unread, so the session reopens then reads one message at a time. |
| `an_imap_batch_naming_no_uid_is_read_one_message_after_another` | fake `imap::tests::Scripted` host | P | refusal_of returning the alone flag; ImapState::reopened keeps it (coroutine: io-imap fetch_stream_batch::body_line_without_uid_errs_for_fallback). UidMissing sets the session's alone flag, so later batches are read one message at a time. |

### rust/src/mail/smtp.rs (7 of 18)

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_envelope_smtp_cannot_spell_is_refused_unsent` | fake `Scripted` SMTP host | U | extract `envelope(&Composed) -> Result<(SmtpReversePath, Vec<SmtpForwardPath>), SmtpSendError>` from SmtpSession::submit. Refusing the envelope before any byte is the app's address spelling; the fake only proves nothing was sent. |
| `a_submission_refused_leaves_the_next_one_sent` | fake `Scripted` SMTP host | P | extract `SmtpSendError::quits_before_reset(&self) -> bool` from SmtpSession::abandon (RSET: io-smtp tests/rfc5321.rs message::names_the_refused_recipient_and_resets). After a failed send the session sends QUIT unless the send is uncertain, then resets, so the next send gets a fresh greeting. |
| `a_reply_lost_to_the_transport_is_uncertain_past_the_data_alone` | fake `Scripted` SMTP host | P | extract `send_failure(err: SmtpClientError, written: &[u8]) -> SmtpSendError` from submit (coroutine: io-smtp message::a_lost_reply_to_the_body_returns_unconfirmed). Uncertain versus transient is decided from the error and whether the last write ended the data. |
| `a_sending_limit_behind_a_failed_rset_keeps_the_message_queued` | fake `Scripted` SMTP host | P | mail::smtp::refusal (coroutine: io-smtp message::a_lost_rset_wraps_the_first_error). A ResetFailed wrapping a 5.4.5 refusal stays transient: refusal() over a hand-built error. |
| `a_refusal_behind_an_rset_the_transport_lost_is_parked` | fake `Scripted` SMTP host | P | extracted send_failure. A reply code beats a later wire failure in the classification. |
| `a_final_dot_split_across_writes_hands_the_message_over` | fake `Scripted` SMTP host | U | extract the written tail of Client::write as a pure type, then smtp::handed. Detecting the handover relies on the client's tail of written bytes across writes, a pure buffer rule. |
| `a_sending_limit_keeps_the_message_queued` | fake `Scripted` SMTP host | P | mail::smtp::refusal (the test's second half is already pure). Reading a RCPT 550 5.4.5 refusal as a sending limit is refusal() over a hand-built RcptTo error. |

### rust/src/offline.rs (1 of 11)

| Test | Today | Cat | Target |
|---|---|---|---|
| `an_edit_over_a_replaced_body_is_refused_with_its_code` | fake `Holding` host serving the store | C | io_pimdir `PimdirMutate` (edit with ifMatch over another object), driven by hand; assert `wire::MutateFailureJson::from` keeps body-replaced and `From<BridgeError>` gives none. Library: io-pimdir src/mutate.rs a_guarded_remove_refuses_a_replaced_body covers the shared branch. Drives io-pimdir PimdirMutate through a store-serving Host; it can be driven by hand the way edit_over already does. |

### JVM tests outside java-011

Paths are under android/app/src/test/java/org/pimalaya/ unless they start with android/client. A class faking the bridge client and nothing else conforms and is not listed (22 classes, 213 tests, `FakePeople` and the subclasses of `MailClient`, `ContactClient`, `CalendarClient`, `OfflineClient` among them); neither are the 102 classes (716 tests) faking nothing. The Robolectric shadows `sqlite/ShadowHostSqliteConnection` and `sqlite/ShadowHostCursorWindow` run the real SQLite 3.18.2 natives, a real implementation; the inline `AbstractExecutorService` of five setup tests runs posted work on the test thread and stands in for no external system: both conform.

| Test class (tests) | Today | Cat | Target |
|---|---|---|---|
| mail/MailBodiesTest (13) | fake `MailBodies.Host`, a production seam | U | the body step over the real host wiring, faking only `MailClient`; the seam goes (see Test-only code) |
| mail/MailFillTest (4) | fake `MailFill.Host`, a production seam | U | the fill queue over the real store (libpimalaya.so) and a gate value, faking only `MailClient` if a download is reached; the seam goes |
| pimdir/PimdirEngineTest (9) | fake `Remote extends PimdirEngine` | U | the real domain engine over a fake bridge client, as 9380b2a0 did for the other engine tests |
| calendar/CalendarPoolTest (4) | fake `Watched extends PimdirEngine` | U | same: the real `CalendarEngine` over a fake `CalendarClient` |
| TasksTabSyncTest (3) | `MainActivity` subclass overriding `syncCalendars`, `syncContacts`, `syncAll`; `FakeAndroidKeyStore` | U | pulls counted through a fake bridge client under the real `SyncCoordinator`; the hooks become private |
| WritesAfterAPassTest (17) | same `MainActivity` hooks; `FakeAndroidKeyStore` | U | same |
| client/ThrottleStopTest (2) | loopback TLS CardDAV stub answering 503, written by hand | F | deleted once client/throttle.rs `a_stop_cuts_a_throttled_wait_short` is a pure test (`throttle::after_wait`) and a JVM unit test pins android/client `Transport.pause` returning false on `stopWaits` and on an interrupt |
| android/client TransportTest (8) | local `ServerSocket` stub answering once then closing or resetting | F | Q12: keep (the close and the reset are the OS's acts on a real socket, so K), or delete with no replacement since no container resets on demand |
| setup/LoopbackRedirectTest (1) | the production OAuth loopback listener on a real socket, a stray local client written by hand | K | Q12: the system under test is the production listener and the peer is the OS socket |
| calendar/CalendarMirrorTest (23) | `FakeCalendarProvider` (in-memory CalendarContract) and `Server extends PimdirEngine` | K | Q11: a platform stand-in Robolectric lacks; the engine half becomes a fake `CalendarClient` either way |
| contact/ContactPhoneDeletionTest (4) | `RawContacts implements PhoneSpoke`, `Mirror extends PhonePass` (a ContactsContract mirror) | K | Q11: a platform stand-in |
| pimdir/SyncVectorsTest (1) | `Scripted extends Stager`, `StoreContext extends ContextWrapper` | K | Q11: pimdir's SYNC §11 vectors script the remote by definition |
| `FakeAndroidKeyStore` users: account/SecureStoreTest (4), account/TokenRenewalTest (2), contact/CardMoveTest (4), HardeningTest (4), setup/PendingGrantTest (14), setup/AccountCommitTest (6), setup/AccountRemovalTest (1), setup/GoogleNoticeTest (3), sync/SignInRefusalsTest (2) | `FakeAndroidKeyStore`, a JCA provider for the AndroidKeyStore the JVM lacks (TokenRenewalTest also fakes `TokenRenewal.Refresh`, Q13) | K | Q11 |
| `StubHost` and `WrongGrantTest.FlowHost` users: contact/ContactEngineDavCreateTest (8), contact/ContactWriterStaleTest (4), contact/ContactWriterGoogleTest (9), contact/ContactFormTest (1), sync/SyncProgressTest (4), ui/BackgroundTest (3), setup/WrongGrantTest (1), setup/BrowserLeftTest (3), setup/FullCalendarGrantTest (3), setup/SignInAgainTest (4), sync/FirstSyncAheadTest (1) | an activity with no chrome (`ui.Host`, `SetupShell`, `SyncCoordinator.Screens`); five of them also `FakeAndroidKeyStore` | K | Q11 |

`FakeAndroidKeyStore` is used by 16 classes (72 tests), seven of them counted in other rows above.

### e2e suite (integration)

Paths are under android/app/src/e2eTest/java/org/pimalaya/. Targets: mail `google-gmail`, `google-imap`, `microsoft-imap`, `fastmail-jmap`, `fastmail-imap`; contacts `fastmail-carddav`, `fastmail-jmap-contacts` (skips, no capability); calendar `google-gcal`, `fastmail-caldav`, `fastmail-jmap-calendar` (skips, no capability).

| Test | Today | Cat | Target |
|---|---|---|---|
| E2eMailListTest `aFirstPassListsAScratchMailboxWhole`, `anOpenedMessageIsStoredMarkedReadAndKept` | accounts, every mail target | I | keep |
| E2eMailStepTest `loadMoreStepsAMailboxPastItsFirstStep`, `aGmailMessageUnderTwoLabelsIsReadOnceAndFiledInBoth` | accounts, every mail target (the second Gmail only) | I | keep |
| E2eMailWriteTest `markersArePushedAndAKeywordIsKept`, `aDeleteMovesIntoTheTrashThenErases` | accounts, every mail target | I | keep |
| E2eMailSendTest `aMessageSentToSelfIsDeliveredFiledOnceAndDrained`, `onMobileDataTheOutboxGoesOutAndNothingIsListed` | accounts, mail targets but `fastmail-jmap` ("a JMAP account sends nothing yet") | I | keep; JMAP send is a gap |
| E2eContactsTest `aContactRoundTripsThroughTheAddressBook`, `aContactWrittenElsewhereIsDeleted`, `aContactCreatedOnThePhoneIsDeleted` | account `fastmail-carddav` | I | keep |
| E2eCalendarTest `anEventRoundTripsThroughAScratchCalendar`, `anEventWrittenElsewhereIsDeleted`, `anEventCreatedOnThePhoneIsDeleted` | accounts `google-gcal`, `fastmail-caldav` | I | keep |
| E2eTaskTest `aTaskIsCapturedClarifiedFiledAndWaitedOn` | account `fastmail-caldav` | I | keep |

## Test-only code in production files

Rust (line ranges read at 0dfc6904):

| File | Lines | Count | What removing it needs |
|---|---|---|---|
| rust/src/client/fake.rs (`FakeServer`, `FakeRequest`, `FakeResponse`, `BoxedServer`, `FakeStore`, `FakeOnce`, `jmap_session`, `hand`, `hand_queue`, `hand_front`, `parse`, `unchunk`, `reason`), declared `#[cfg(test)] pub mod fake` in rust/src/client.rs | 1-461; client.rs 16-17 | 463 | Every D, U, C, O, P and F row of the 26 test modules importing it rewritten or deleted; `jmap_session` copied into the 7 test modules that build a session (ruling 5) or replaced by a JSON literal |
| rust/src/app/random.rs (`RandomCounted`, counted IMAP tags) and the `#[cfg(not(test))]` / `#[cfg(test)]` switch of rust/src/app.rs | 1-64; app.rs 28-33 | 70 | Nothing needs counted tags once the scripted IMAP and SMTP hosts go (hand-driven tests answer whatever tag the coroutine writes); deleted with client/net.rs `the_catalogue_draws_random_bytes` (D) |
| rust/src/search/floor.rs (SQLite 3.18.2 by dlopen), `#[cfg(test)] mod floor` in rust/src/search.rs | 1-265; search.rs 21-22 | 267 | No network, a real SQLite: moved under the search tests module (rust/src/search/tests/floor.rs); rust/src/search/coverage/tests.rs uses it too, so a copy there (ruling 5) or its 7 tests folded into search/tests.rs (Q7) |
| rust/src/calendar/vectors.rs (pimdir GTD writer vectors), `#[cfg(test)] mod vectors` mid-file in rust/src/calendar.rs | 1-172; calendar.rs 32-33 | 174 | A pure test misplaced: moved into the tests of rust/src/calendar/edit.rs; it reads ../../pimdir or PIMALAYA_PIMDIR_VECTORS and passes silently without them, so it never ran in CI (Q8) |
| rust/src/offline/shape.rs `APP`, `INNER`, `prepared`, `expanded`, `wraps`, `uncommented` | 35-37, 55-137 | 86 | Moved into rust/src/offline/shape/tests.rs; rust/src/ffi/offline.rs's floor test gets its own copy of `prepared` and the three helpers (ruling 5) |
| rust/src/search/shape.rs `APP` | 43-45 | 3 | Moved into rust/src/search/tests.rs, its only user |
| rust/src/search/coverage.rs `coverage` | 150-172 | 23 | Moved into rust/src/search/tests.rs, its only user |
| `Host::sleep` default body in rust/src/client.rs | 140-144 | 5 | `JniHost` overrides it and only test hosts use the default: the method becomes required once the test hosts go |
| `Host::now` in rust/src/client.rs | 146-149 | 4 | Overridden by test hosts only (`JniHost` keeps the default): goes once the throttle decisions take `now` as a parameter (P rows of client/throttle.rs) |
| Crate doc on tests in rust/src/lib.rs | 79-84 | 6 | Rewritten to the two levels (unit tests in src/, the e2e suite over JNI) |
| Total | | 1,101 | |

The compiler guarantees the rest: every module is private in a cdylib and no `dead_code` allowance exists, so an item not under `#[cfg(test)]` is used by the library itself.

Java (found by reading every member the main sources declare against its callers in main and in tests, plus the main sources' comments naming tests):

| File | Lines | Count | What removing it needs |
|---|---|---|---|
| android/app/src/main/java/org/pimalaya/mail/MailBodies.java `MailBodies.Host` ("so the step itself can be tested"), one production implementation (anonymous class in sync/SyncCoordinator.java l.1146) | 145-160 | 16 | The step reads its collaborators directly (the gate as a value, downloads through `MailEngine` and the bridge `MailClient`); MailBodiesTest's 13 tests fake only `MailClient` |
| android/app/src/main/java/org/pimalaya/mail/MailFill.java `MailFill.Host` ("so the queue itself can be tested"), one production implementation (sync/SyncCoordinator.java l.1118) | 57-64 | 8 | The queue takes the gate as a value and reads `MailStore` edges itself (a real store in tests); MailFillTest's 4 tests rewritten |
| android/app/src/main/java/org/pimalaya/MainActivity.java package-private `syncCalendars`, `syncContacts`, `syncAll`, used inside the class only, overridden by TasksTabSyncTest and WritesAfterAPassTest | 1524-1530, 1560-1568 | 16 | Made private (or the method references pointed at `SyncCoordinator`); the two tests count pulls through a fake bridge client |
| android/app/src/main/java/org/pimalaya/phone/PhoneQueue.java `of` answering null "for an isolated test device" whose application is no `Owner` | 69-75 | 7 | Robolectric tests and the e2e harness run under an application that is an `Owner` (a test `Application` in src/test, or the app's own), then `of` casts and its callers' null checks go (Q15) |
| android/app/src/main/java/org/pimalaya/sync/BackgroundCheck.java non-`Owner` return ("a context outside the app (the e2e harness) names no job") | 189-193 | 5 | Same as `PhoneQueue.of` (Q15) |
| android/app/src/main/java/org/pimalaya/account/MergedFilter.java `isActive`, no production caller, asserted by MergedFilterTest (6) and MailFilterDefaultsTest (2) | 132-137 | 6 | Deleted; the tests assert what the bar reads (Q14) |
| android/app/src/main/java/org/pimalaya/pimdir/PimdirBlobs.java `quarantined`, no production caller, read by PimdirDbTest (7) and PimdirStorageTest (1) | 278-288 | 11 | Deleted; the tests list the store's quarantine/ directory themselves |
| android/app/src/main/java/org/pimalaya/account/Endpoints.java `secure`, no production caller, asserted 7 times in EndpointsTest | 25-29 | 5 | Deleted with its assertions, or wired where a credential leaves if that guard is wanted (Q14) |
| android/app/src/main/java/org/pimalaya/setup/SetupPlan.java `signIns`, no production caller since 046996af, asserted by SetupPlanTest (3) | 200-229 | 30 | Deleted with its assertions, or wired again (Q14) |
| android/app/src/main/java/org/pimalaya/setup/SubmitOption.java four-argument constructor, called by SetupPlanTest only | 49-51 | 3 | SetupPlanTest calls the seven-argument constructor production uses |
| android/app/src/main/java/org/pimalaya/account/TokenRenewal.java `TokenRenewal.Refresh`, one production implementation (sync/SyncPasses.java l.388-410, the bridge's `AccountClient.refresh`), faked by TokenRenewalTest | 29-32 | 4 | Kept if a refresh callback counts as faking the bridge client; otherwise `renew` takes the `AccountClient` and the test fakes it (Q13) |
| Total | | 111 | |

Not test code but found on the way: android/app/src/main/java/org/pimalaya/account/AccountConnection.java's two- and three-argument constructors (l.26-32) have no caller anywhere (Q14).

## Fakes in tests/

rust/tests/ does not exist. The bridge's fakes live in its src/ test modules, standing in for `JniHost` (the Java transport and store) under the `app!` catalogue's net module, and go with the rows they serve: about 5,800 lines, the pure data builders beside them kept where a pure test still uses them.

| File under rust/src | Lines | Stands in for | Fate |
|---|---|---|---|
| client/net.rs `Chunks`, `read_all`, `Pooled`, `url_open`, `line` | 122 | The Java transport under the net module (reads in chunks, pooled connections) | Deleted with the 10 rows |
| client/throttle.rs test `impl Client` `http_read_next` (l.1025-1038), `Scripted` (l.1242-1326) | 99 | The Java transport answering HTTP bytes, with a clock and a sleep | Deleted with the 21 P rows |
| client/trust/tests.rs `Scripted`, `moved`, `principal_found`, `principal`, `metadata` | 103 | HTTP servers redirecting, through the transport | Deleted with the 12 rows |
| client/webdav.rs `page`, `advertising`, `cutting`, `refusing` (l.234-314), shared with rust/src/contact.rs and rust/src/calendar.rs | 78 | A DAV server | Deleted with the drain rows of the three files |
| account/discovery.rs `TcpResolver`, `mx_over_tcp` (l.545-613) | 68 | A DNS resolver over TCP | Deleted with the 2 rows |
| account/identity.rs `gmail`, `graph`, `jmap` (l.268-325) | 56 | Gmail, Graph and JMAP servers over `FakeServer` | Deleted with the 12 rows |
| offline.rs `Holding` (l.1142-1171) | 30 | The Java `OfflineDriver` behind `Host::serve` | Deleted with the C row |
| mail/imap/tests.rs `Message`, `Scripted` (l.68-449), `unreadable`, `expand`, `imap_day`, `day_of`, `daily`, `delta_after_enable`, `Boxes` (l.1286-1478), `signed`; `Scripted`, `daily`, `state` shared with mail/session.rs | 701 | An IMAP server (scripted bytes; `Boxes` a mailbox model) | Deleted with the 34 rows; the O rows get their own server bytes, written per test |
| mail/smtp.rs `Scripted` (l.658-785), `to` | 137 | An SMTP server | Deleted with the 7 rows |
| mail/session.rs `submitted`, `said`, `parked_uncertain`, `jmap_answer`, `read_three`, `imap_session`, `three_bodies` | 145 | Gmail, Graph, JMAP and IMAP servers | Deleted with the 5 rows |
| mail/gmail/tests.rs `FakeBatcher` and its JSON and batch builders (`batch_calls`, `batch_response` shared with gmail_step) | about 376 | The Gmail API and its batch endpoint | Deleted with the 12 rows; a builder a pure test keeps is copied into gmail_step's tests if still needed (ruling 5) |
| mail/gmail_step/tests.rs `FakeGmail`, `Account`, `Remote`, `Harness` and their impls | about 787 | The Gmail API and the Java step loop | Deleted with the 9 rows |
| mail/jmap/tests.rs `FakeMail` and impl, `account`, `mailbox_ids_over`, four inline handlers | about 218 | A JMAP mail server | Deleted with the 15 rows |
| mail/jmap_step/tests.rs `FakeAccount` and impl, `account`, `session`, `ids` | 108 | A JMAP mail server | Deleted with the 3 rows |
| mail/msgraph/tests.rs `FakeGraph` and impls, `Remote`, `sync` helpers, the `bodies` module helpers, three inline handlers | about 760 | Microsoft Graph mail | Deleted with the 22 rows |
| calendar/gcal/tests.rs `FakeCalendar` and impls, `Sent`, `calendar`, `whole`, `refused_with`, `meeting`, `filing_m` | about 369 | Google Calendar API | Deleted with the 28 rows |
| calendar/jmap/tests.rs `FakeCalendar`, `FakeEvents` (a CalendarEvent/set emulator) and impls, `serve`, `methods` | about 270 | A JMAP calendar server | Deleted with the 25 rows |
| calendar/caldav.rs `SYNC_REPORT`, `multistatus`, `capabilities`, `create`, `refused`, `move_refused`, `multiget_refusing_one` | 109 | A CalDAV server | Deleted with the 12 rows |
| calendar/msgraph/tests.rs two `FakeGraph` and impls, `calendar`, `graph`, `requested`, `one_by_one_requests`, an inline handler | about 368 | Microsoft Graph calendar | Deleted with the 20 rows |
| calendar.rs `created_floating` (l.1067-1112) | 46 | Google Calendar and Graph answers to a create | Deleted with the 3 rows |
| contact/carddav.rs `create`, `multiget_refusing_one`, `update_lost_once`, `absolute_hrefs` | 128 | A CardDAV server | Deleted with the 8 rows |
| contact/gpeople.rs `FakePeople` and impl, `names`, `pages`, `batches`, `account`, `holding`, `applied`, `updates`, `update`, `held_after` | 214 | The People API | Deleted with the 14 rows |
| contact/jmap.rs `FakeBook`, `FakeAccount`, `asked`, `round`, `push`, `edited_behind_the_listing` | 279 | A JMAP contacts server | Deleted with the 7 rows |
| contact/msgraph.rs `FakeGraph` and impl, `FakeEdited`, `folder`, `batches`, `singles`, `one_by_one`, `requested` | 205 | Microsoft Graph contacts | Deleted with the 12 rows |

Test helpers shared across Rust test modules through `pub mod tests` that are no fakes, each copied into every module using it (ruling 5): rust/src/calendar.rs's tests `ROMANCE` and `object` (10 modules: anchor, conflict, edit, expand, occurrence, phone, read, series, task, zone), rust/src/ffi.rs's tests `assert_key_order` (7: contact/dedup, fields, form, group, merge, sync, mail/read), rust/src/offline/wire.rs's tests `enumerated` (gmail_step and mail/msgraph tests), rust/src/mail.rs's tests `error` and `nested` (mail/msgraph tests, mail/read), the store fixtures of rust/src/offline.rs's tests `io_pimdir_spec` and `io_pimdir_spec_dir` (offline/store, mail/read, mail/msgraph tests, search/tests), and rust/src/search/tests.rs's `index`, `placement`, `refreshed`, `unix` (search/coverage/tests). The `pub mod tests` declarations then become private.

Java fakes live in src/test, not in production, so ruling 5 asks no copy of them: `FakeAndroidKeyStore` (17 files), `calendar/FakeCalendarProvider`, `contact/FakePeople` (a `ContactClient`, conforming), `ui/StubHost`, `setup/WrongGrantTest.FlowHost` and its three subclasses, the fixtures `client/CalendarFixtures`, `mail/MailFixtures`, `pimdir/ItemFixtures`, and the two SQLite shadows. Their fates are the rows of "JVM tests outside java-011".

## Integration gaps

Behaviour no test covers against a real implementation once the fakes go (ruling 8), with what would cover it. The e2e suite is the only integration level, so each is an e2e target or case.

1. Microsoft Graph, everything (the Android e2e Graph gap): mail listing, delta, bands, batches, copy and send (`a_graph_send_cut_after_its_status_is_parked_uncertain`), calendar series writes (`GraphSeriesCreate`, `GraphEntryUpdate`), contacts and their folder walk, `/me` asking `proxyAddresses` for the grant check. The bridge addresses `/me`, which the app-only token of the e2e suite cannot: a `msgraph` target on the Microsoft test account (microsoft@pimalaya.onmicrosoft.com) once a delegated refresh token is supplied (`MICROSOFT_GRAPH_REFRESH_TOKEN`, cairn/changes/e2e-suite tasks).
2. JMAP send: E2eMailSendTest skips `fastmail-jmap` ("a JMAP account sends nothing yet") although the bridge sends over JMAP (`JmapSend`) and the Fastmail token's session offers submission: lift the skip on the Fastmail account. The submission gate of `Identity::aliases` rides on the same case.
3. JMAP contacts and calendars (`JmapCardRound`, CalendarEvent/set, `sendSchedulingMessages`, a destroy converging on NotFound): the Fastmail token's session lists neither capability, so `fastmail-jmap-contacts` and `fastmail-jmap-calendar` skip. A Fastmail token granting them, or a Stalwart container offering JMAP contacts and calendars.
4. Google People contacts (no `google-people` target since Google's CardDAV was retired on 2026-11-07): a target on the Google test account (google@pimalaya.org, contacts scope delegated to the service account), covering paging by `nextPageToken`, the batchGet chunks and the stale-etag reread.
5. Google Calendar beyond one page (`pageToken`, untested even today) and the 409 of a meeting inserted twice under one iCalUID: cases on `google-gcal`.
6. The OpenID metadata fallback of `oauth_server_metadata` (an issuer publishing no RFC 8414 document): Google's issuer serves only OpenID configuration; a read-only discovery case on the Google account.
7. Not gaps, for the record: the sampled IMAP floor (no SORT) already runs live on `google-imap` and `microsoft-imap`; the throttle and resend policies (429, 503, a reused connection lost) cannot be provoked on a real server and stay P unit tests; CalDAV without sync-collection and IMAP without MOVE exist on no account or family container (Q18).

## Questions for the owner

1. D rows on library tests (26 of the 34). With the correction, a library test driving a coroutine by hand from tests/ is H in its library and still covers; one running through a fake module (io-jmap tests/scripted/net.rs `NetServer` and the like) is F there and may be rewritten or deleted. Delete each app D row once its library's own two-level-tests inventory keeps the covering test (proposed), or now?
2. D rows on this crate's own pure tests (7): account/oauth.rs `an_oauth_failure_crosses_with_its_causes`, mail/imap/tests.rs `a_member_is_named_by_its_header_not_its_uid` and `a_plain_imap_url_is_refused_before_any_byte`, calendar/msgraph/tests.rs `a_series_moved_on_graph_writes_nothing` and `a_refusal_beside_a_failure_keeps_the_edit_waiting`, mail/msgraph/tests.rs `the_store_holds_the_size_graph_states` and `a_fresh_session_widens_and_fills_a_folder_it_never_listed`. Accepted?
3. A closure standing for a fetch: `client::msgraph::batched(send, urls)`, `client::jmap::paged(fetch)`, `GmailRun` reshaped like `JmapRun`, the Graph contact folder walk over a closure. Counted as pure unit tests (proposed, U rows), or each an app-owned coroutine like the O rows?
4. Scope of ruling 6. The revision names eight O coroutines. Other multi-request sequences stay pure decisions: `GcalEntry::update` going on past a failed occurrence (P), `Gpeople::update_card` reading again at most once (P), Graph `read_entries` (batch, then alone, P), the IMAP copy probe (`copy_owed`, P), the DAV sync fallback (`collection_fallback`, U), and the HTTP exchange of `Client::http_read` (resend, waits, begin, settle, reset) split into `throttle::verdict`, `lost`, `classify` and `Exchange` (P). Should any of them be O instead, for example one host coroutine `Exchange::step(event, now, jitter) -> Action`?
5. The U and P line: 24 rows moved from U to P and 9 from P to U under "P is a decision taken on a failure". Confirm the rule.
6. Library tests to add before the app's copy goes: io-pim-discovery, a read lost on a fresh DNS-over-TCP connection is not asked again (the F row); io-jmap, ContactCard/changes `cannotCalculateChanges`, `rateLimit` on EmailSubmission/set, `replyTo` and `sendTo` absent in `a_series_is_written_as_a_jscalendar_2_0_object_without_its_method`; io-gmail, `messages.send` answered 200 with a body that is not JSON; io-msgraph, a mail send answered with an unparsable or short body; io-smtp, a lost RSET by a transport read failure (only EOF today); io-imap, a bare line inside a LIST answer and EXAMINE skipping an undecodable line.
7. The SQLite floor: rust/src/search/floor.rs moves under the search tests module; rust/src/search/coverage/tests.rs needs it too. A second 265-line copy there (ruling 5), or its 7 tests folded into rust/src/search/tests.rs so one copy serves?
8. rust/src/calendar/vectors.rs never runs in CI (.github/workflows/tests.yml checks out android alone). Vendor pimdir's conventions/gtd vectors with `include_str!` and fail when one is missing, or check out pimdir in CI? unfog's src/shared/task/vectors.rs has the same pattern.
9. The `Host` trait: once the test hosts go, `JniHost` is its only implementation. Keep `Client<H: Host>` generic as the I/O boundary minus `Host::now` (proposed), or make the client concrete?
10. search/tests.rs `index_weight_per_message` (ignored, a sizing run asserting nothing) and `the_floor_library_is_the_floor` (checks the environment): delete or keep?
11. Java platform and UI stand-ins (K, 110 tests): `FakeAndroidKeyStore` (16 classes, 72 tests), `FakeCalendarProvider` (CalendarMirrorTest), the ContactsContract mirror of ContactPhoneDeletionTest, the scripted `Stager` of SyncVectorsTest, the chrome-less activity hosts `StubHost` and `FlowHost` (11 classes). Does java-011's "Robolectric where a test genuinely needs Android types" cover them (keep), or must each go, and to what (the device checklist, the e2e suite)?
12. Java loopback tests: android/client TransportTest (8) runs the transport against a hand-written `ServerSocket` that closes or resets, and setup/LoopbackRedirectTest (1) runs the production OAuth listener against a hand-written stray client. Keep either as OS-level tests (K), or delete (no container resets a connection on demand)?
13. `TokenRenewal.Refresh`: a callback whose only production implementation is the bridge's `AccountClient.refresh`. Does faking it count as faking the bridge client (keep), or does `renew` take the `AccountClient` so the test fakes the client class itself?
14. Production members with no production caller, kept alive by tests: `Endpoints.secure` (a credential guard nothing calls), `SetupPlan.signIns` (orphaned by 046996af), `MergedFilter.isActive` (the bar reads something else); and `AccountConnection`'s two unused constructors. Delete them with their assertions (proposed), or wire any back?
15. `PhoneQueue.of` and `BackgroundCheck` refuse a context whose application is no `Owner`, for Robolectric and the e2e harness. Run both under an `Owner` application (a test `Application` in src/test for Robolectric, the app's own for e2e) so the branches go?
16. The e2e suite runs by hand only (`workflow_dispatch`). As the app's only integration level, should it run on a schedule in CI with the accounts' secrets, as the libraries' live suites do?
17. The bridge has no integration level of its own: a cdylib with private modules cannot be linked from rust/tests/. Accept the e2e suite over JNI as its integration level (proposed), or expose an rlib for a rust/tests/ suite against containers (Stalwart for JMAP contacts and calendars)?
18. CalDAV without sync-collection and IMAP without MOVE (the `ImapRelocate` fallback) exist on none of the accounts or family containers. Unit coverage only (proposed), or a container configured without them?
