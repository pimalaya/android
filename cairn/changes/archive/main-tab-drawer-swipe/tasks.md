---
cairn: tasks
id: main-tab-drawer-swipe
---

# Tasks

- [x] Inspect the shared drawer, main-tab lists, existing touch handling and SlidingMenu reference.
- [x] Have the human review intent and select continuous finger-tracked opening.
- [x] Reuse DrawerLayout's public touch API, rendering, settling and accessibility without adding dependencies.
- [x] Implement shared gesture handling for all five main tabs, with one direction decision per gesture and correct child cancellation.
- [x] Preserve vertical scrolling, pull-to-refresh, taps and child interception requests; handle cancellation and multi-touch.
- [x] Assemble the debug APK.
- [x] Verify all five tabs on an emulator with an existing account, including partial finger tracking and scrolling populated mail, without changing account settings or clearing app data.
- [x] Fold the delta into the offline-store spec, update CHANGELOG.md, write the landing log and archive this change.
