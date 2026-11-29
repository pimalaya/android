---
cairn: log
id: main-tab-drawer-swipe
date: 2026-11-29
capabilities:
  - offline-store
---

# Finger-tracked drawer opening on every main tab

Mail, Contacts, Calendar, Tasks and Files now open the accounts drawer from a rightward content swipe. The drawer follows the finger and settles open or closed on release using DrawerLayout's existing distance and velocity handling.

Direction is chosen after the platform touch threshold and remains fixed for the gesture. Horizontal capture cancels the child touch sequence; vertical scrolling and pull-to-refresh keep their input. Taps, small jitter and multi-touch do not initiate full-content opening, and cancellation closes an unfinished opening drag.

SwipeDrawerLayout adapts only DrawerLayout's drag event coordinates to its edge-capture API. Child coordinates remain unchanged. The existing component retains drawer rendering, scrim dismissal, state and accessibility, without reflection, private fields or new dependencies. Full-content opening is limited to the five main lists. Account cards refresh before an opening drag.

## Validation

- Debug APK assembly passed.
- All five tabs were checked on an emulator with an existing account, including partial finger-tracked opening, vertical-gesture isolation and scrolling populated mail. App data and account settings were preserved.

The offline-store capability gains the main-tab drawer gesture requirement. CHANGELOG.md includes the user-facing addition.
