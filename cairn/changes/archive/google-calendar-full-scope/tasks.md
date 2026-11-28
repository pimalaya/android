---
cairn: tasks
change: google-calendar-full-scope
---

# Tasks

- [x] Oauth.java: `GOOGLE_SCOPES` holds `calendar`; `fixedScope` maps the old pair to `calendar`; `covers` counts `calendar` as covering the pair; OauthTest follows
- [x] GoogleNotice keyed on `calendar`
- [x] OnboardingFlow: comments follow; NarrowCalendarGrantTest replaced by FullCalendarGrantTest (the scope asked, failing against the old scope set; `calendar` unticked leaves the calendar out)
- [x] AccountEntryTest: a grant holding `calendar` takes over a domain on the old pair, failing against the literal `covers`
- [x] Rust: identity.rs docs and tests on `calendar` with the older pair still checked; oauth.rs test string
- [x] e2e: E2eTarget's token and fixture ask `calendar`
- [x] `cargo fmt`, `cargo test` in rust/, `:app:assembleDebug` and `:app:testDebugUnitTest` green
- [x] Spec folded (onboarding), log, CHANGELOG; oauth-verification's scope-audit.md verdict and tasks.md §1 follow
- [ ] Owner: Data Access page lists `calendar` in place of the pair; the e2e service account's domain-wide delegation lists `calendar`, then `google-gcal` run; the Android sign-in clip re-filmed
