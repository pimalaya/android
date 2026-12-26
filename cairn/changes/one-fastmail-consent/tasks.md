---
cairn: tasks
change: one-fastmail-consent
---

# Tasks

Java paths are relative to android/app/src/main/java/org/pimalaya/.

Parked 2026-11-19 by the owner until JMAP calendars work; the same day the owner set up a Fastmail account on JMAP for every domain and met one consent.

- [x] Live check of several `resource` parameters on one grant: Fastmail takes two, IMAP and SMTP (the owner's device, 2026-12-26). One consent over IMAP, CardDAV and CalDAV is therefore open again, never tried; the route taken stays JMAP calendars
- [x] CalDAV resource: never the SRV shard. Done 2026-12-26 in io-pim-discovery and the bridge (cairn/log/2026-12-26-a-grant-names-its-servers.md): the host the PACC document names is kept, its resource read from the issuer's `protected_resources`
- [ ] Re-verify on device that the Fastmail calendar grant no longer fails with `invalid_target`
- [ ] Waits on jmap-calendar-writes landing (device test, fold)
- [x] Fastmail's JMAP session serves `urn:ietf:params:jmap:calendars` (device log, 2026-11-19), recorded in docs/providers.md
- [x] The setup already offers JMAP for every Fastmail domain (owner's setup, 2026-11-19): no ranking change needed
- [x] A Fastmail OAuth setup asks one consent: checked on the device by the owner, 2026-11-19
- [ ] delta.md (spec/onboarding.md), fold, log, CHANGELOG
