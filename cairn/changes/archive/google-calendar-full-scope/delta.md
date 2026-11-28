---
cairn: delta
change: google-calendar-full-scope
---

# Delta

## ADDED Requirements

### Requirement: Google's calendars are asked as the full calendar scope
The app's Google client SHALL ask, for calendars, `https://www.googleapis.com/auth/calendar`, so release builds ask exactly four Google scopes: `https://mail.google.com/`, `https://www.googleapis.com/auth/calendar`, `https://www.googleapis.com/auth/contacts` and `https://www.googleapis.com/auth/tasks`. Where a grant from an earlier release holds `https://www.googleapis.com/auth/calendar.events` or `https://www.googleapis.com/auth/calendar.calendarlist.readonly`, the new grant SHALL ask for `calendar` in their place, and a grant holding `calendar` SHALL count as covering them, so it takes over the domains the older grant signed in. A calendar SHALL sign in only when `calendar` comes back from Google's consent page. A grant holding the older pair SHALL keep syncing until its next sign-in. The check that a grant signed in as the account's address SHALL read the primary calendar's id off the calendar list (`calendarList.get("primary")`), under `calendar` or the calendar list's scope, so an older grant is still checked.

#### Scenario: Calendar unticked on Google's consent page
- GIVEN a Google calendar signing in again
- WHEN the consent page grants the tasks but not the calendar
- THEN the calendar does not land, its page says Calendar was not allowed, and the account keeps its earlier sign-in

#### Scenario: A calendar granted the events and the list by an earlier release
- GIVEN a Google calendar whose grant holds `calendar.events` and `calendar.calendarlist.readonly`
- WHEN it syncs, then signs in again
- THEN it syncs on that grant, and the new sign-in asks for `calendar` and neither of the two

## MODIFIED Requirements

## REMOVED Requirements

### Requirement: Google's calendars are asked as their events and their list
