---
cairn: log
change: a-grant-names-its-servers
date: 2026-12-26
---

# A grant names its servers

The owner signed in to Fastmail by the browser over IMAP and SMTP and got `invalid_target` (device log, 2026-12-26 11:59): the authorization URL carried no `resource`. The code was the same before the io-free migration.

- `SetupPlan.resourceOf` gives a text service the origin of its authorization endpoint, which an option carrying only an issuer does not know. The bridge now reads the resources itself, from the issuer's metadata and the servers the grant covers (`grant_resources`), and `oauthServerMetadata` returns them. They travel as a list to the authorization URL, no longer as an extra, which held one.
- A server the issuer does not list stops the grant with both names, where the browser came back with `invalid_target`.
- The calendar grant failed the same way since 2026-11-04: merging kept Fastmail's SRV backend (`dNNNNNN.caldav.fastmail.com`) over the host its PACC document names bare. `search_pacc` resolves that host first, so both are resolved and the parent wins.
- Grouping is unchanged: mail, contacts and calendars over IMAP, CardDAV and CalDAV stay three consents (one-fastmail-consent).

Seen on the owner's device the same day, with this build: the sign-in and the first sync over IMAP go through, so Fastmail takes two resources in one grant and its IMAP server the token. Not confirmed yet: a message sent over SMTP, contacts and calendars one by one.

Capabilities moved: onboarding.
