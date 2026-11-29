---
cairn: change
id: main-tab-drawer-swipe
status: landed
created: 2026-11-29
---

# Open the accounts drawer with a swipe on every main tab

## Why

The main lists share an accounts drawer, but its standard edge gesture does not provide opening from the main content. The user wants a rightward swipe on every main tab without confusing it with vertical scrolling or pull-to-refresh.

## What

- Enable rightward swipes beginning in the main content on Mail, Contacts, Calendar, Tasks and Files, including empty lists.
- Use the existing drawer and account-refresh entry point. Keep the burger, closing cross, scrim, Back and accessibility behavior.
- Resolve direction only after the platform touch threshold. Once a gesture is vertical, do not reinterpret it as drawer opening later in the same touch sequence. Once claimed as horizontal, cancel the child gesture so it cannot scroll, refresh or activate a row.
- Ignore taps, small jitter, leftward opening gestures and cancelled or multi-touch opening attempts. Do not add full-content drawer opening to editors, detail pages, settings or onboarding.
- Use CustomViewAbove as a direction-detection reference, not as a new SlidingMenu dependency or a wholesale replacement of the app's navigation.

## Approved interaction

The human selected continuous finger-tracked opening, not an animation triggered after completing a swipe. The drawer SHALL follow horizontal finger movement and settle open or closed on release according to distance and velocity. Retain DrawerLayout's rendering, settling and accessibility if its public touch API can support this; do not use reflection or access its private fields.

## Validation

Build the debug app and verify finger-tracked opening on all five main tabs, vertical scrolling, pull-to-refresh, cancellation and existing drawer controls. Preserve app data and account settings when updating the installed APK. See the landing log for validation results.

## Not included

No changes to the drawer's appearance, app navigation, sync intervals, the earlier sign-in-again fix or unrelated work. No new production dependency or copied legacy sliding-menu implementation.
