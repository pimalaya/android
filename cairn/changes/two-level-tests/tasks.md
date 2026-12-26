---
cairn: tasks
change: two-level-tests
---

# Tasks

No git write, no device, no live account in any step below; live runs of the e2e suite are the owner's.

Carried out on 2026-12-14 (uncommitted, for the owner's review). Questions 1 to 5 were taken as the inventory proposes them (execute brief: a D row is deleted once its covering test is confirmed in the other repository's working tree now, listed under "D covers"); questions 6 to 18 stay open and their rows are untouched.

## Owner rulings

- [ ] Rulings on questions 6 to 18 of proposal.md (1 to 5 taken as proposed, see above)
- [x] Baseline written down: rust/ lib test binary 777 passed, 1 ignored (the crate has no features, so `--all-features` and the default run the same binary); JVM 1,099 (`:app:testDebugUnitTest` 1,084, `:client:testDebugUnitTest` 15); e2e 15 tests in 7 classes (not run by this change)

## Libraries first

- [x] The library tests cited by the library D rows confirmed present in each library's working tree on 2026-12-14 (see D covers); their keeping under each library's own two-level-tests change is checked by the family's final sweep
- [ ] The library tests of question 6 added (io-jmap ContactCard/changes `cannotCalculateChanges` and the others): no app row waits on them any more (the rows were rewritten as unit tests of the app's own mapping), they stay library gaps

## Test helpers per module (ruling 5), no behaviour change

- [x] rust/src/calendar.rs tests `ROMANCE`, `object` copied into the 10 calendar test modules using them
- [x] rust/src/ffi.rs tests `assert_key_order` copied into the 7 modules using it, then deleted from ffi.rs
- [x] rust/src/offline/wire.rs tests `enumerated` (no user left, deleted), rust/src/mail.rs tests `error` and `nested`, rust/src/offline.rs tests `io_pimdir_spec` and `io_pimdir_spec_dir` (copied into offline/store, mail/read, mail/msgraph tests, search/tests, then deleted from offline.rs); every `pub mod tests` and `pub(crate) mod tests` back to a private `mod tests`
- [x] rust/src/search/tests.rs `index`, `placement`, `refreshed`, `unix` copied into rust/src/search/coverage/tests.rs (with `served` and `refreshed_in`)
- [x] `jmap_session` copied into the test modules building a session (client/jmap.rs from a JSON literal, mail/jmap/tests.rs)

## Test code out of production files, no behaviour change

- [x] rust/src/offline/shape.rs `APP`, `INNER`, `prepared`, `expanded`, `wraps`, `uncommented`: `APP` and `uncommented` into rust/src/offline/shape/tests.rs, `prepared` and its helpers into rust/src/ffi/offline.rs's floor test
- [x] rust/src/search/shape.rs `APP` into rust/src/search/tests.rs
- [ ] rust/src/search/coverage.rs `coverage` (`#[cfg(test)]`, 23 lines): left, see Left for the owner
- [ ] rust/src/search/floor.rs under the search tests module, as question 7 rules
- [ ] rust/src/calendar/vectors.rs into the tests of rust/src/calendar/edit.rs, its vectors made to run in CI as question 8 rules

## Pure rewrites (U, P), domain by domain

- [x] client/: net.rs, throttle.rs (the decisions take `now` and `jitter` as parameters), trust/tests.rs, http.rs, jmap.rs (plus pure tests of `paged`), msgraph.rs (pure tests of `batched` and `alone`), webdav.rs (`sync_step`, `drain_page`, `alone_rows`, `alone_read`, `keep_served`)
- [x] account/: discovery.rs, identity.rs (`judge`, `graph_addresses`), oauth.rs (`require_https_issuer`)
- [x] mail/imap/tests.rs, mail/smtp.rs, mail/session.rs (the SMTP split-dot row over `client::keep_tail`)
- [x] mail/gmail/tests.rs (`ReadQueue`, `send_addresses` for the identity rows), mail/gmail_step/tests.rs (`GmailRun` over closures), mail/jmap/tests.rs, mail/jmap_step/tests.rs, mail/msgraph/tests.rs
- [x] calendar/caldav.rs (`collection_fallback`), calendar/gcal/tests.rs, calendar/jmap/tests.rs, calendar/msgraph/tests.rs, calendar.rs (`round_complete`), calendar/occurrence.rs (`refuse_ranges`, `no_instance` tests)
- [x] contact/carddav.rs, contact/gpeople.rs, contact/jmap.rs, contact/msgraph.rs, contact.rs (`round_complete`)

## Coroutines (O, C)

The O coroutines yield app-level steps; the production driver runs each step as one run, exactly as before, and hands the result back, so the coroutine owns the order and the decisions and the behaviour is kept by construction (each fake-driven O test was run once against the new driver before it was deleted).

- [x] `ImapRelocate` (mail/imap/relocate.rs): the relocation without MOVE, an io-imap-level coroutine driven by hand with the server's bytes
- [x] `ImapFloor` (mail/imap/floor.rs): sorted, sampled and checked branches; `ImapSession::floor` drives it over the session's cached reads
- [x] `JmapSend` (mail/jmap/send.rs): identities, mailboxes, upload, import, submit, destroy on refusal
- [x] `JmapCardRound` (contact/jmap.rs): state, query pages, changes, get chunks
- [x] `GcalSeriesCreate` and `GcalEntryUpdate` (calendar/gcal/write.rs)
- [x] `GraphSeriesCreate` and `GraphEntryUpdate` (calendar/msgraph/write.rs)
- [x] C rows: offline.rs `PimdirMutate` by hand; calendar/msgraph/tests.rs and contact/msgraph.rs resume io-msgraph's get coroutines by hand one step

## Fakes removed

- [x] The F row of account/discovery.rs deleted: io-pim-discovery holds `only_a_kept_connection_lost_is_asked_again`
- [x] The D rows deleted once their covering test was confirmed (D covers below)
- [x] Every fake helper of proposal.md "Fakes in tests/" gone (`grep -rn 'impl.*Host for' rust/src` lists `JniHost` alone)
- [x] JVM: ThrottleStopTest deleted, replaced by the pure `throttle::after_wait` test (rust/src/client/throttle.rs `a_stop_cuts_a_throttled_wait_short`) and android/client TransportPauseTest (`anInterruptCutsAThrottledWaitShort`, `aStoppedJobCutsAThrottledWaitShort`)
- [ ] JVM: TransportTest and LoopbackRedirectTest as question 12 rules
- [x] JVM: PimdirEngineTest and CalendarPoolTest over the real `CalendarEngine` and a fake `CalendarClient`; CalendarPoolTest's two write-watch asserts (every write under the store's lock, no overlapping writes) needed the overridden `applied` and went, MailPoolTest still pins the lock for mail
- [ ] JVM: the K rows as question 11 rules

## Seams out of production

- [x] rust/src/client/fake.rs and `#[cfg(test)] pub mod fake` in rust/src/client.rs deleted
- [x] rust/src/app/random.rs and the cfg switch of rust/src/app.rs deleted (the catalogue's random module is io-random-std in the tests too), with the `io-random` dev-dependency it alone used
- [x] `Host::now` deleted, `Host::sleep` required (question 9 taken as proposed: `Client<H: Host>` stays generic); rust/src/lib.rs's test paragraph rewritten to the two levels
- [x] Java: `MailFill.Host` gone (`MailFill.edges`, `Queue(Context, MailStore, String)` taking the gate per call); MailFillTest over a real store, the real filter and `MailEngine.widen`, faking only `MailClient` (plus `aMailboxTheFilterUnticksIsNotFilled`)
- [ ] Java: `MailBodies.Host`: left, see Left for the owner
- [x] Java: `MainActivity` `syncCalendars`, `syncContacts`, `syncAll` private; WritesAfterAPassTest runs the real activity; TasksTabSyncTest counts pulls through fake bridge clients set in the activity's `clients` field by reflection, under the real `SyncCoordinator` (FakeAndroidKeyStore kept, Q11)
- [ ] Java: `PhoneQueue.of` and `BackgroundCheck` non-`Owner` branches as question 15 rules
- [ ] Java: `MergedFilter.isActive`, `PimdirBlobs.quarantined`, `Endpoints.secure`, `SetupPlan.signIns`, `SubmitOption`'s four-argument constructor and `AccountConnection`'s two unused constructors as question 14 rules; `TokenRenewal.Refresh` as question 13 rules

## Integration gaps (ruling 8)

- [ ] e2e: a `msgraph` mail, calendar and contacts target on the Microsoft test account once a delegated refresh token is supplied (the e2e Graph gap)
- [x] e2e: JMAP send on `fastmail-jmap` (the two skips in E2eMailSendTest lifted; compiled, run by the owner's dispatch)
- [ ] e2e: JMAP contacts and calendars on a Fastmail token granting them, or on a Stalwart container
- [ ] e2e: a `google-people` target on the Google test account
- [ ] e2e: Google Calendar paging past one page and a meeting inserted twice on `google-gcal`; the OpenID metadata fallback against Google's issuer
- [ ] The e2e schedule as question 16 rules

## Gate

- [x] In rust/ through `nix develop --command` with CARGO_INCREMENTAL=0: `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` (780 passed, 1 ignored), `cargo deny check` (advisories, bans, licenses, sources ok)
- [x] `nix develop --command gradle -p android :app:assembleDebug :app:testDebugUnitTest :client:testDebugUnitTest --console=plain`: :app 1,083 tests (3 skipped, 0 failures; 1,084 before: ThrottleStopTest's 2 moved to :client, MailFillTest +1), :client 17 (15 before, TransportPauseTest +2)
- [x] Test counts per binary before and after, every deleted test named by its row in proposal.md (below)
- [ ] `sh cairn/verify.sh` conformant

## Close

- [ ] Spec fold if a requirement moves (none: tests only), log cairn/log/2026-12-14-two-level-tests.md, change set to landed and archived once the owner rows are ruled and done

## Counts

rust/ lib test binary (one binary, no features): 777 passed and 1 ignored before, 780 passed and 1 ignored after. 125 test names left the binary and 128 came in; most rows were rewritten under their own name in the same module. The 54 names with no successor of the same name:

- Rewritten under another name: net `an_upgrade_asking_alpn_is_refused` (as `an_upgrade_asking_alpn_or_another_host_is_refused`), throttle `a_minute_quota_refusal_waits_for_the_next_minute_then_succeeds` (as `a_minute_quota_refusal_waits_for_the_next_minute`), trust `a_dav_redirect_to_another_server_is_refused` and `a_jmap_session_redirect_to_another_server_is_refused` (merged as http.rs `a_redirect_to_another_server_is_refused`), caldav `an_entry_read_whole_keeps_the_bytes_served` and carddav `a_card_read_whole_keeps_the_bytes_served` (as webdav.rs `a_body_read_whole_keeps_the_bytes_served`), carddav's two lost-write rows (as throttle.rs tests of `lost`), calendar/msgraph `a_hundred_and_twenty_events_ride_a_few_batches` (as `a_series_costs_one_listing_a_window`), calendar/jmap `a_write_racing_another_client_lands_nothing_and_waits` (merged into `a_set_refused_for_its_state_waits`), imap `an_append_of_a_message_the_mailbox_holds_is_skipped` and `a_relocation_run_again_after_a_lost_copy_files_one_copy` (as `a_copy_run_again_after_a_lost_answer_files_one_copy` and relocate.rs `a_relocation_run_again_files_one_copy`), imap `a_sorted_floor_widens_its_window_and_reads_no_header_twice` (as floor.rs `a_sorted_floor_widens_its_window_until_it_is_full` and `headers_held_are_not_read_again`), mail/msgraph `the_first_chunk_lands_before_any_delta_link_exists` and `an_interrupted_first_pass_resumes_from_its_page` (as `an_uncovered_round_lists_a_band_and_a_covered_one_walks_the_delta`, `an_interrupted_round_resumes_from_its_page`), gmail `a_raw_read_names_a_message_gone_apart_from_the_read` (the 404 to Gone mapping in `an_inner_answer_is_read_gone_busy_minute_daily_or_failed`; the sort into `Sources::gone` is a two-arm match no test pins).
- D, F and C rows: the D covers below, the discovery F row, and `the_catalogue_draws_random_bytes` (the seam it tested is gone).

## D covers

Each covering test was found in the named working tree on 2026-12-14; the family's final sweep checks them all again.

| Deleted row | Covering repository: file, test |
|---|---|
| account/discovery.rs `a_first_resolver_stream_lost_is_dropped_unasked_again` (F) | io-pim-discovery: `only_a_kept_connection_lost_is_asked_again` |
| account/oauth.rs `an_oauth_failure_crosses_with_its_causes` | android: rust/src/error.rs `a_coroutine_failure_crosses_with_its_causes` |
| client/net.rs `a_chunk_past_the_free_space_is_read_whole` | io-free: src/buffer.rs `unconsumed_bytes_grow_up_to_the_limit_then_fail`, tests/api.rs `consumed_bytes_are_compacted_before_growing` |
| client/net.rs `an_empty_chunk_ends_the_stream` | io-free: tests/api.rs `read_until_fails_at_eof` |
| client/net.rs `the_catalogue_draws_random_bytes` | io-random-std: tests/random.rs `a_coroutine_is_answered_by_the_host` |
| client/trust `a_redirect_to_plain_http_is_refused` | io-http: `redirect_follow_leaving_https_never_asks`; io-webdav: `follow_redirects_asks_a_decision_for_a_propfind` |
| client/trust `an_endless_redirect_stops_after_five_hops` | io-webdav: `follow_redirects_stops_after_five_redirects` |
| client/trust `an_endless_download_redirect_stops_after_five_hops` | io-jmap: `redirects_bounded_whatever_the_host_decides` |
| client/trust `a_blob_download_is_not_followed_to_plain_http` | io-jmap: `a_redirect_leaving_https_is_refused_unasked` |
| client/trust `oauth_metadata_is_the_issuers_own` | io-pim-discovery: `metadata_is_used_only_when_it_names_the_issuer_asked`, `metadata_naming_a_cleartext_endpoint_is_refused` |
| client/trust `a_dav_listing_that_is_not_whole_is_refused` | io-webdav: `parse_multistatus_as_fails_on_a_body_that_is_not_a_whole_multistatus`, `list_cards_maps_address_data_entries` |
| calendar/caldav.rs `an_event_google_files_elsewhere_is_kept_under_googles_name` | io-webdav: `create_item_prefers_the_location_id_when_the_server_relocates`, `id_from_location_takes_the_last_segment` |
| calendar/caldav.rs `an_event_filed_as_asked_is_kept_under_the_name_asked` | io-webdav: `create_item_uses_the_id_verbatim`; android e2e `E2eCalendarTest#anEventRoundTripsThroughAScratchCalendar` |
| contact/carddav.rs `a_card_google_files_elsewhere_is_kept_under_googles_name` | io-webdav: `create_card_prefers_the_location_id_when_the_server_relocates` |
| contact/carddav.rs `a_card_filed_as_asked_is_kept_under_the_name_asked` | io-webdav: `create_card_uses_the_id_verbatim` |
| calendar/gcal `an_id_reaches_google_encoded_once` | io-gcal: tests/paths.rs `writes_every_id_as_one_encoded_segment` |
| calendar/gcal `a_first_round_lists_in_full_and_keeps_the_token` | android e2e: `E2eCalendarTest#anEventRoundTripsThroughAScratchCalendar[google-gcal]` |
| calendar/jmap `a_calendar_larger_than_a_page_is_read_page_by_page` | android: rust/src/client/jmap.rs `a_listing_larger_than_a_page_is_read_page_by_page` |
| calendar/jmap `one_occurrence_moved_sends_that_occurrence_alone` | io-jmap (src/): `a_first_override_sets_the_member_whole`, `an_occurrence_moved_again_patches_its_override_alone`, `an_override_folds_into_recurrence_overrides` |
| calendar/jmap `one_occurrence_deleted_is_excluded_in_the_event` | ical-rs: tests/jscalendar.rs `converts_added_and_excluded_dates_to_overrides`; android: calendar/series.rs `one_occurrence_deleted_is_an_exdate_on_the_series` |
| calendar/jmap `an_override_removed_is_nulled_alone` | io-jmap (src/): `overrides_are_patched_one_recurrence_id_at_a_time` |
| calendar/jmap `an_object_of_two_events_is_refused_for_good` | io-jmap (src/): `an_object_of_two_events_is_refused` |
| calendar/msgraph `a_series_moved_on_graph_writes_nothing` | android: calendar/msgraph/tests.rs `a_write_against_a_moved_event_answers_412` |
| calendar/msgraph `a_refusal_beside_a_failure_keeps_the_edit_waiting` | android: rust/src/error.rs `a_pim_refusal_is_told_by_its_status_and_never_by_a_quota` |
| contact/gpeople `an_update_keeps_the_organizations_the_card_cannot_hold` | io-gpeople (src/v1/rest/people/vcard/tests.rs): `an_update_keeps_the_sub_fields_the_vcard_cannot_show`, `an_unedited_vcard_erases_nothing_under_the_widest_mask` |
| contact/gpeople `an_expired_token_starts_over` | io-gpeople (src/v1/send.rs): `an_expired_sync_token_is_told_by_its_code` |
| contact/msgraph `a_hundred_and_twenty_changed_contacts_ride_six_batches` | android: rust/src/client/msgraph.rs `a_hundred_and_twenty_reads_ride_six_batches_of_twenty` |
| contact/msgraph `a_contact_gone_before_its_lone_read_is_left_out`, `any_other_failure_of_a_lone_read_fails_the_read` | android: rust/src/client/msgraph.rs `a_lone_read_gone_is_none_and_any_other_failure_fails` |
| mail/gmail `a_batched_read_equals_a_single_read` | io-gmail: tests/batch.rs `reads_every_answer`; android: gmail/tests.rs `a_metadata_read_becomes_a_decoded_envelope` |
| mail/imap `a_member_is_named_by_its_header_not_its_uid` | android: mail/listing.rs `a_member_is_named_by_its_message_id_never_its_handle`, imap/tests.rs `a_fetched_header_block_names_the_member` |
| mail/imap `a_plain_imap_url_is_refused_before_any_byte` | android: client/trust/tests.rs `signing_in_requires_tls` |
| mail/jmap `a_request_refused_as_a_jmap_problem_keeps_its_status` | io-jmap: tests/rfc8620.rs `http_error_returns_status`, `problem_details_return_request_error`, `problem_outside_the_jmap_namespace_returns_status`; android: error.rs `a_status_the_failure_carries_itself_still_crosses` |
| mail/jmap `an_enumeration_stating_no_total_reads_every_page` | android: client/jmap.rs `a_server_stating_no_total_is_read_until_an_empty_page` |
| mail/jmap `an_enumeration_short_of_its_total_is_none` | android: client/jmap.rs `a_listing_cut_short_of_its_total_is_never_complete` |
| mail/msgraph `widening_three_times_lists_each_band_once` | io-pimdir: `a_connector_bound_to_no_scope_lists_the_band`, `a_widening_lists_the_one_band_it_lacks`; android: `a_band_filters_on_the_date_header_exactly` |
| mail/msgraph `the_store_holds_the_size_graph_states` | android: mail/msgraph/tests.rs `the_size_is_the_expanded_mapi_size`, `a_read_by_id_expands_the_size_percent_encoded` |
| mail/msgraph `an_undated_message_survives_a_widening` | io-pimdir: tests/scoped_sync.rs `a_band_round_keeps_an_undated_member_it_does_not_list`, src/sync.rs `a_band_round_finds_no_undated_member_absent` |
| mail/msgraph `a_fresh_session_widens_and_fills_a_folder_it_never_listed` | android: mail/session.rs `a_fresh_session_reads_the_roster_on_its_first_lookup` |

## Left for the owner

- rust/src/search/coverage.rs `coverage` (`#[cfg(test)]` in a production file): moving it to search/tests.rs opens five private items of coverage.rs (`Scoped`, `Group`, `Filled`, `scoped`, `fill`) to the crate, or moves the SEARCH §11 coverage check into search/coverage/tests.rs beside the floor; tied to question 7.
- rust/src/search/floor.rs (Q7), rust/src/calendar/vectors.rs (Q8), search/tests.rs `index_weight_per_message` and `the_floor_library_is_the_floor` (Q10).
- `MailBodies.Host` (MailBodiesTest, 13): the host reads the gate per account just before that account's blocking download, routes downloads through the coordinator's per-account session pools and reports progress to the UI. Reading the gate once as a value would change when it is read; moving the pools and sessions into `MailBodies` needs a SecureStore account in the test (Q11); a pure split leaves the per-account loop untested. A design choice for the owner.
- The Java rows of questions 11 to 15 and the e2e gaps needing an account or a token (1, 3, 4, 5, 6).
- Found on the way, not this change's: cairn/spec/mail.md (l.654) says "A JMAP account, which sends nothing yet, ... SHALL stage none", while the bridge sends over JMAP (`JmapSend`) and Java stages a sent copy for it (`MailSubmit.stageSentCopy`).
