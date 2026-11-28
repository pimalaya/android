---
cairn: log
change: google-calendar-full-scope
date: 2026-11-28
---

# Google's calendars asked as the full calendar scope

Decided by the owner on 2026-11-28 (oauth-verification, next-steps.md §3 D3): the Google project now holds the desktop clients beside Android, so it asks one broad scope per domain, the union of the clients' uses, and release builds ask exactly four Google scopes: `https://mail.google.com/`, `https://www.googleapis.com/auth/calendar`, `https://www.googleapis.com/auth/contacts`, `https://www.googleapis.com/auth/tasks`. This undoes the scope choice of narrow-google-calendar-scope (2026-11-07) and keeps its other work: the identity check still reads `calendarList.get("primary")`, which `calendar` covers.

- Oauth.java: `GOOGLE_SCOPES` holds `calendar`; `fixedScope` asks `calendar` in place of `calendar.events` or `calendar.calendarlist.readonly` (what an older grant brings in through the union a new grant asks), and keeps io-pim-discovery's `calendar` as is; `withTasks` and `domainScope` still take either.
- `Oauth.covers` counts `calendar` as covering the older pair, so a new grant takes over the domains an older grant signed in (`AccountEntry.regrantable`) instead of leaving it beside.
- GoogleNotice keys its calendar row and the fine print's identity line on `calendar`; OnboardingFlow's consent needs follow `fixedScope`, so a calendar lands only when `calendar` comes back.
- Rust: `Identity::of` keeps reading a calendar identity under `calendar` or the calendar list's scope, so older grants stay checked; tests and the oauth.rs test string on `calendar`.
- e2e: the `google-gcal` token and its fixture ask `calendar`, which covers creating and deleting the seeded calendars, so the fixture's extra `calendar.calendars` is gone. Not run: the e2e service account's domain-wide delegation must list `calendar` first.
- Older grants: a refresh names no scope, and every call the app makes under them (events, the calendar list, `calendarList.get`) is covered by the pair, so they keep syncing until the next sign-in, which asks `calendar`.
- Regressions, each run against Oauth.java's old `GOOGLE_SCOPES`, `fixedScope` and literal `covers` (4 of 19 failed there): FullCalendarGrantTest `theGrantAsksForEveryCalendarInPlaceOfTheEventsAndTheList` (replacing NarrowCalendarGrantTest), OauthTest `googlesCalendarIsAskedAsTheFullScope` and `theFullCalendarCoversTheOlderEventsAndList`, AccountEntryTest `theFullCalendarTakesOverAnOlderEventsAndListGrant`. The Rust side changes no behaviour (`Identity::of` already took `calendar`), its tests now ask `calendar` and keep the older pair. `cargo test` (749 passed, 1 ignored), `:app:assembleDebug` and `:app:testDebugUnitTest` (1084 tests, 3 skipped, none failed) green. Not tried against Google live.

Capabilities moved: onboarding (requirement "Google's calendars are asked as their events and their list" removed, "Google's calendars are asked as the full calendar scope" added in its place).
