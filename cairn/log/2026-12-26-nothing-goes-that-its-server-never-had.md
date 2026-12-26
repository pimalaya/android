---
cairn: log
change: nothing-goes-that-its-server-never-had
date: 2026-12-26
---

# Nothing goes that its server never had

The data angle of the audit before the merge, on the phone. Each has a test that failed on the code before.

- **A mailbox gone from the roster** went from the store with the target of a staged move, a delete into a trash renamed since included: the source then pushed a plain delete, the last copy of the message. `PimdirCollections.replace` keeps a collection holding a body the server has not got (`COLLECTION_HOLDS_UNSENT`); a forgotten account still drops everything.
- **A 412 retried unguarded** on the word of a listing as old as the pass replaced, or deleted, a card edited elsewhere since. The card is read again first (`ContactEngine.stillAtBase`), one request more on a 412 alone. A server refusing its own ETags still takes the edit.
- **Two pages naming one DAV member** were summed, a removal winning over the later write (`drain_page`).
- **A member refused once** was missed for good, the token past its change: such a round states no token.

Left: the UIDVALIDITY of a mailbox renumbered between a pass's listing and its writes (rust/src/mail/imap.rs `select`), which Neverest now compares.

Capabilities moved: carddav-sync, mail.
