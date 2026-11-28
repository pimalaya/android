---
cairn: change
id: google-calendar-full-scope
status: landed
created: 2026-11-28
---

# Google's calendars asked as the full calendar scope

## Why

Owner decision of 2026-11-28 (oauth-verification, next-steps.md §3 D3 and §7): Google's verification reviews the project, not each client, and the project now holds the desktop clients beside Android. It asks one broad scope per domain, the union of the clients' uses, so the Data Access page and both consent screens hold four scopes: `https://mail.google.com/`, `https://www.googleapis.com/auth/calendar`, `https://www.googleapis.com/auth/contacts`, `https://www.googleapis.com/auth/tasks`. One consent line per domain is also clearer for the user, and leaves room for calendar management later. This undoes the scope choice of narrow-google-calendar-scope (2026-11-07), which asked `calendar.events` with `calendar.calendarlist.readonly`.

## What

- Oauth.java: `GOOGLE_SCOPES` holds `calendar` in place of the pair; `fixedScope` asks `calendar` wherever the pair comes from (a grant from the releases that asked it, through the union a new grant asks), and keeps `calendar` from io-pim-discovery's Google rule as is; `withTasks` and `domainScope` keep taking either.
- A grant holding `calendar` covers one holding the pair (`Oauth.covers`), so a new grant takes over the domains an older pair grant signed in (`AccountEntry.regrantable`) rather than living beside it.
- OnboardingFlow: a calendar page's consent needs become `calendar`, so a calendar lands only when it comes back from Google's consent page.
- GoogleNotice keys its calendar row and its fine print on `calendar`.
- The identity check keeps `calendarList.get("primary")` (rust/src/calendar/gcal.rs), which `calendar` covers; `Identity::of` keeps reading a calendar identity under `calendar` or the calendar list's scope, which older grants hold.
- e2e: the app's token and the calendar fixture's ask `calendar` (it covers creating and deleting the seeded calendars); rust/src/account/oauth.rs test string follows.

Grants from the releases that asked the pair keep syncing: a refresh names no scope, every call they make (event reads and writes, the calendar list, `calendarList.get`) is covered by the pair, and the identity check still runs under the calendar list's scope. Their next sign-in asks `calendar`.

Out of scope: calendar management (create, rename, delete a calendar), Google CalDAV (stays dropped), the demo video, the Google console (Data Access page, the e2e service account's domain-wide delegation).
