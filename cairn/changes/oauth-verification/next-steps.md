---
cairn: change
id: oauth-verification
part: next steps
---

# Next steps (2026-11-27)

The family is released (2026-11-26). This part takes stock of what still stands between the Android app and production sign-in, answers whether the plan is "two Google clients, one video each", and proposes an order. Draft to iterate with the owner; decisions land in proposal.md and tasks.md once taken.

## 1. Where things stand

- Google: the "Pimalaya" project is In production and unverified (warning screen, 100 new users over the project's lifetime). The Android submission went in 2026-11-08, the checklist reply with the 10:01 video on 2026-11-11. On 2026-11-15 Google asked for a CASA AL1 assessment, due 2027-02-12, yearly; the decision between option A (AL1, CLIs joining) and option B (withdraw `https://mail.google.com/`) was deferred until the CLIs were released (tasks.md §2). They are, so that decision is now the blocker, and it is dated: a 2 to 6 week assessment must start by early January.
- The CLIs' Desktop client, deleted from the project on 2026-11-11 (tasks.md §2), was restored by the owner on 2026-11-27 with its id unchanged: `803561575535-41415ghqi04uibrl6t5umg3p27stdhqr`. No repository names it (checked 2026-11-27): ortie's README still tells users to bring their own Desktop client (7-day refresh tokens while in testing). Ortie shows no disclosure before sign-in yet.
- Microsoft: no review, so nothing blocks signing in. Publisher verification (the badge) was refused twice for a domain mismatch (2026-11-16, 2026-11-21); the fix under way is declaring pimalaya.org in the RNE (INPI guichet unique), which needs the owner's chip ID card to sign. Entra configuration items in tasks.md §3 are still unticked.
- pimalaya.org expires on 2026-12-21.

## 2. Two Google clients, one video each?

Yes, with four precisions:

- Both clients sit in the one "Pimalaya" project (decided 2026-11-07): an Android client (exists, filmed) and the Desktop client `803561575535-41415ghqi04uibrl6t5umg3p27stdhqr` shared by every CLI (created 2026-11-08, deleted 2026-11-11, restored 2026-11-27).
- The CLIs never open the browser themselves: ortie does (`ortie auth get`), and the other CLIs read the token it stores. So "the desktop client" is in practice ortie's sign-in plus the CLIs that use the token, and ortie is where the in-app disclosure and its confirm step must live.
- The Android video stays, but its sign-in clip is re-filmed since Android moves to `calendar` (D3); its calendar part still holds. The desktop video is a second link sent in the same review thread.
- Google reviews the project, not each client: "all OAuth clients within a project requesting restricted scopes must be ready for verification once submitted" (support.google.com/cloud/answer/13463817). A Desktop client added now is reviewed with Android, and if it fails, Android waits with it.

## 3. The decisions to take first

**D1. Option A or B** (tasks.md §2, CASA item). The owner's message assumes A. What A still needs before committing: a TAC Security quote, and whether one AL1 engagement covers the Android app and the desktop clients together (CASA is written for web and mobile apps; a desktop CLI's fit is unknown). Ask TAC now, it costs nothing.

**D2. Desktop client now, or Android first.** Recommendation: join now only if TAC confirms one engagement covers both; otherwise Android alone first, the Desktop client in a second submission once Android is verified.
- Joining now: one CASA, one review thread, the desktop work fits inside the CASA weeks. Risk: a desktop gap (disclosure judged too weak, a scope question) stalls Android.
- Android first: Android unblocked on its own merits. Risk: the Desktop client's later review may ask for a CASA of its own (unknown, ask Google in the thread).
- Since the restore, the Desktop client sits again in the project under review while the CLIs are not ready, the very reason it was deleted on 2026-11-11. Harmless as long as no build ships it and the reviewer does not ask; if D2 goes to Android first, delete it again before Google's next look (a deleted client stays restorable 30 days, so restore it within that window or the id changes).

**D3. The scopes: one broad scope per domain** (owner, 2026-11-27). Android's five were cut to Android's use; the CLIs use more, so the project asks one broad scope per domain instead of an Android-shaped list, and the Data Access page holds four scopes, the union of the clients'.

| Domain | Scope | Desktop client | Android client |
|---|---|---|---|
| Mail | `https://mail.google.com/` | himalaya, himalaya-tui, neverest: Gmail API by default, delete for good; IMAP and SMTP over XOAUTH2 as the manual alternative | delete for good (asked today) |
| Calendar | `calendar` | calendula: events, calendars created and deleted, ACL, settings, free/busy; Google CalDAV; neverest | events plus calendar management to build (§5), moving from the narrow pair |
| Contacts | `contacts` | cardamum, neverest (People API) | asked today |
| Tasks | `tasks` | unfog, its Google Tasks backend to build (§5) | asked today |

Ruled by the owner on 2026-11-27:
- Gmail settings scopes (`gmail.settings.basic`, restricted) left out of the first version, to decide later. `users.settings.updateVacation` accepts `gmail.settings.basic` alone, `sendAs.create` `gmail.settings.sharing` alone and only for service accounts with domain-wide delegation (Gmail API reference, read 2026-11-27): himalaya's settings writes stay on a client of the user's own meanwhile. Whether the settings reads pass under `https://mail.google.com/` goes to the CLI scope audit.
- Google CardDAV (`carddav`) left out: cardamum reaches Google contacts through the People API.
- cardamum's other contacts (src/gpeople/other_contact): `otherContacts.list` accepts `contacts.other.readonly` alone (People API reference, read 2026-11-28), so they stay on a client of the user's own too, unless that sensitive scope joins; the CLI scope audit lists the rest.
- Android asks the four scopes, `calendar` in place of `calendar.events` + `calendar.calendarlist.readonly`: one line per domain on the consent screen, clearer for the user, and room for calendar creation and deletion later. Cost: narrow-google-calendar-scope undone (`GOOGLE_SCOPES`, `domainScope`, the identity check keyed on the scope string, the discovery mapping, the e2e token; scope-audit.md lists the halfway traps), the Android sign-in clip re-filmed (the consent screen must show the page's scopes) and the Android justification reworded. Risk: a reviewer may still ask why the Android client wants `calendar` while it manages no calendar; the answer is the project's desktop clients.
- unfog's `tasks` on the desktop client is planned (owner). It is not asked until unfog ships Google Tasks (today a google-tasks proposal, no io-gtasks dependency, last commit 2026-11-04): a scope the desktop consent screen shows with no use filmed is the "scope for an unbuilt feature" Google refuses. Since `tasks` is approved for the project through Android, adding it to the desktop client's samples later should need no new review (inferred from verification being per project, to confirm in the thread). Same reasoning would have let Android take `calendar` later; the owner prefers it now for the consent screen's sake.

`calendar` brings Google CalDAV within the shipped client (calendula's caldav backend, journal later), and needs a justification and a likely "downscoping" question, answered with calendula's calendar, ACL and free/busy commands and with CalDAV, observed to refuse every narrower token tried (§5).

**D4. Which apps the video shows** (owner, 2026-11-28). Google reviews OAuth clients and scopes, not the programs behind a client: per client, the sign-in (disclosure, consent screen naming Pimalaya, the client id in the address bar) and each scope it asks, through the feature that needs it (support.google.com/cloud/answer/13463817: "how the data is accessed on each OAuth client"). So one app per scope is enough, not every app on the client:
- Android client: the Android video, its sign-in clip re-filmed for `calendar`. The CLIs alone cannot stand for it: the video is per client, and only the Android sign-in shows the Android client's id (`803561575535-v7nav2ev8dvv995g3j3mhnoq5423abco`) and its consent screen; the Android client is also the one the review is about. Cost: one phone take (01-signin.mp4), then assemble-video.sh over ~/Videos/pimalaya-oauth-demo/ with the other clips kept as filmed.
- Desktop client: ortie's sign-in, then himalaya (mail), calendula (calendar), cardamum (contacts), and unfog (tasks) once the desktop client asks `tasks`.
- Not filmed: himalaya-tui and neverest, which use the same client for the same scopes and add no use. They are not named in the justifications (every use a justification names must be filmed, checklist of 2026-11-10); the brand privacy policy already covers every app.

## 4. Before the desktop video (if D1 is A)

1. CLI scope audit, like scope-audit.md for Android: every Google call of himalaya, calendula, cardamum and neverest against the D3 scopes, and which commands the four domains leave out (the Gmail settings reads and writes).
2. ortie: a disclosure of the data accessed and its use, then an affirmative confirm (a y/N prompt), before the browser opens, for accounts on Pimalaya's Google client; and a way through for `--json` and handoff flows that still shows it to a human.
3. The restored Desktop client's id and secret (non-confidential) in ortie's README and config samples, after checking in the console that its secret survived the restore, with the D3 desktop scopes exactly (`https://mail.google.com/`, `calendar`, `contacts`): the README's Google block also lists `calendar.events`, `calendar.calendarlist.readonly` and `carddav` today.
4. Privacy policy (websites sites/www/content/privacy.md): names IMAP, SMTP and CalDAV beside the APIs, since the shipped client reaches them too (done 2026-11-28, websites a1dd90a, not yet published).
5. An ortie release carrying 2 and 3, so the video films a released build.
6. Test account: Pimalaya's access revoked at https://myaccount.google.com/permissions; the seed messages, label, second calendar and contact label in place.
7. Android, for D3: `calendar` in place of the narrow pair (code, e2e, the discovery mapping), a release build, the sign-in clip re-filmed and re-joined, the Data Access page and the calendar justification rewritten for both clients.

## 5. The condensed desktop video

Goal: about 3 minutes against Android's 10. One screen split in two, terminal on the left, the browser on the right signed in to the same account, so each command and its proof on the web sit in the same frame and need no separate web clip. Title cards of 3 seconds name the scope of each part.

What cannot be cut (Google's checklist, 2026-11-10): the sign-in unbroken in one take, the app name on the consent screen, every scope expanded, the client id in the address bar, each scope's feature working, every write and delete shown landing in Google's own web app, and the permanent delete purged from Gmail since it is `https://mail.google.com/`'s reason. What can: breadth. One create, one edit, one delete per scope, not every command.

### What each scope must show, and where

Both clients ask the four scopes and each uses all four (owner, 2026-11-28). A scope is shown on each client through a feature no narrower scope allows; that feature is what its justification names, and nothing else is named. Proof on the web after each write, in Google's own app.

**`https://mail.google.com/`.** Narrower would be `gmail.modify`, which cannot delete for good nor sign in to IMAP or SMTP.
- Android, built and filmed (2026-11-11): read, reply, move to a label, delete, then delete from Trash for good.
- Desktop, built: himalaya over the Gmail API, Google's default path for the CLIs as for Android (IMAP and SMTP stay a manual alternative, not filmed and not named): read, reply, trash, then delete for good (`gmail messages delete`, `users.messages.delete`).
- Web: the reply in Sent, the label, the Bin empty and `in:anywhere` finding nothing.

**`calendar`.** Every Calendar API method also takes a granular scope (scope-audit.md, Calendars), so over the API `calendar` is only ever the union of several of them; Google CalDAV takes `calendar`: its guide names no scope ("must use the OAuth 2.0 authentication scheme", developers.google.com/workspace/calendar/caldav/v2/guide, read 2026-11-28), but a token of `calendar.events` + `calendar.calendarlist.readonly` + `calendar.calendars` gets 403 `insufficientPermissions` from the principal discovery on, while full `calendar` works (io-webdav tests/google.rs, calendula log 2026-11-14-google-caldav-credentialed). Probed on 2026-11-28 as the service account in its own primary calendar (PROPFIND principal and collection, PUT then DELETE an event): full `calendar` 207, 207, 201, 204; `calendar.readonly` reads (207) but PUT and DELETE get 403; `calendar.events`, `calendar.events.owned`, `calendar.calendars`, `calendar.calendarlist` and `calendar.acls` each get 403 from the principal on; every granular scope at once reads and is refused writes like `calendar.readonly`. So writing over CalDAV takes `calendar` and nothing narrower, observed rather than documented. The same day, delegated as google@pimalaya.org with `calendar`, calendula created a calendar over the API, added, moved and deleted an event in it over CalDAV (seen moved through the API), shared it with a reader and unshared it, then deleted it; its Google live suite passed 12 of 12.
- Android, to build: event writes (built) plus calendar management touching each granular area: create, rename and delete a calendar (`calendar.calendars`), change a calendar's colour or hide it in the list (`calendar.calendarlist`), share a calendar with a person (`calendar.acls`). With all of them, `calendar` is the honest union of four granular scopes; a reviewer may still propose those four instead (downscoping), and "Unable to use narrower scopes" would not be true for Android alone. The project-level answer is the desktop's CalDAV.
- Android over Google CalDAV, proposed by the owner on 2026-11-28 to give the Android client a use only `calendar` allows: advised against. It revives what drop-google-dav removed on 2026-11-07 for cause (no working `sync-collection` token so every pass lists everything, `If-Match` ignored on DELETE, so a delete can land on an event changed meanwhile, which the sync merge rules forbid), as a second Google path next to the Calendar API that no user would pick, built for the review. The project-level answer to "why `calendar`" is already calendula's CalDAV on the desktop client; on Android, `calendar` is shown through the Calendar API features above. Not documented either way: whether Google wants each client, rather than the project, to need each scope; to ask in the review thread if in doubt.
- Desktop, built: calendula over CalDAV: add, move, delete an event (the decisive part); calendula over the Calendar API: create and delete a calendar, add and remove a sharing rule (`acl create`, `acl delete`).
- Web: the event moved then gone, the calendar in the list then gone, the sharing rule in the calendar's settings then gone.

**`contacts`.** Narrower would be `contacts.readonly`, which refuses every write.
- Android, built and filmed: create, edit, label, delete.
- Desktop, built: cardamum: add, edit, delete a contact.
- Web: the contact edited then gone.

**`tasks`.** Narrower would be `tasks.readonly`, which refuses every write.
- Android, built and filmed: create, rename, complete, delete.
- Desktop, to build: unfog's Google Tasks backend (unfog cairn changes/google-tasks, open since 2026-10-29), then add, complete, delete a task. Until it lands the desktop video cannot be filmed with `tasks` on its consent screen.
- Web: the task completed then gone.

What is left to build, then: on Android, calendar management (create, rename, delete, colour or hide, share), a change of its own with its spec delta, then a calendar clip re-filmed beside the sign-in clip; on the desktop, unfog's Google Tasks backend. The rest is filming.

| Clip | Shows | Scope | Length |
|---|---|---|---|
| 00 intro card | project, Desktop client id, the CLIs | | 0:04 |
| 01 sign-in | `ortie auth get`, the disclosure, `y`, the browser on the consent screen, every scope expanded, the client id in the URL, the token stored | all | 1:00 |
| 02 mail | himalaya over the Gmail API: list, read, send a reply (Sent on the web), trash a message, then delete it for good (gone from the Bin, `in:anywhere` empty) | `https://mail.google.com/` | 1:00 |
| 03 calendar | calendula over CalDAV: add an event, move it, delete it; over the Calendar API: create a calendar, share it, unshare it, delete it; each seen in Google Calendar | `calendar` | 1:10 |
| 04 contacts | cardamum: add a contact, edit it and give it a label, delete it, each seen in Google Contacts | `contacts` | 0:45 |
| 05 tasks | unfog: add a task, complete it, delete it, each seen in Google Tasks (once its Google Tasks backend lands) | `tasks` | 0:40 |

The mail justification for the Desktop client is the Android one: deleting for good, which `gmail.modify` does not permit. IMAP and SMTP over XOAUTH2 also take this scope, but they are the manual alternative for Google (owner, 2026-11-28: the provider APIs first, the standards second), so the video does not show them and the justification does not name them.

assemble-video.sh joins any `NN-name.mp4` folder, so it serves as is.

## 6. Microsoft, in parallel

Not a release blocker: personal accounts and most work tenants consent to an unverified app with a warning; only tenants under the default risk-based policy send users to their admin.

- Now: renew pimalaya.org before 2026-12-21, ideally from an OVH account in the EI's name with its SIRET (a fresh invoice naming the business, one of the documents Microsoft asked for); a legal notice page on pimalaya.org naming the EI.
- Now: tasks.md §3's Entra items (redirect platform, branding, API permissions, admin consent link); none waits for the badge. Tick what is already done.
- Once the ID card arrives: the RNE declaration of pimalaya.org, then the third business verification with the new RNE extract, the renewal invoice and the legal notice page, all in the exact legal name.

## 7. The plan (2026-11-28)

The owner's order (CalDAV in calendula, test accounts, videos, the request, the CASA quote), with what it missed put in place. Option A and joining the Desktop client now are taken as decided (D1, D2).

0. Now, whatever else waits:
   - Renew pimalaya.org before 2026-12-21 (the consent screen's links and the authorized domain hang on it), from an OVH account in the EI's name if possible (§6).
   - Ask TAC Security for the AL1 quote and whether one engagement covers the Android app and the desktop clients: its answer is weeks away and the assessment must start by early January for 2027-02-12, so it cannot wait for the videos.
   - Check in the console that the restored Desktop client kept its secret.
1. The code, per client:
   - Android: `calendar` in place of `calendar.events` + `calendar.calendarlist.readonly` (narrow-google-calendar-scope undone, scope-audit.md's traps), a release build; calendar management only if the owner keeps it (§5, open question).
   - ortie: the disclosure and its confirm before the browser opens, the restored Desktop client and the four scopes in the README and samples, then a release. Without the disclosure the desktop client fails the review whatever the video shows.
   - unfog: the Google Tasks backend (changes/google-tasks). The long pole: if it slips, the desktop client goes without `tasks` first and adds it once unfog lands (§5, to confirm in the thread).
2. CalDAV with calendula on a user's token: the live tests so far read Google's CalDAV as a service account in its own calendar (io-webdav tests/google.rs, "Not covered: CalDAV as a delegated user"), so check it signed in through ortie with the Desktop client, writes included (add, move, delete); and try the narrow scopes once, for the "observed" claim. With it, the CLI scope audit: every Google call of himalaya, calendula, cardamum and unfog against the four scopes.
3. The texts: the four justifications rewritten for both clients (§5), the privacy policy naming IMAP, SMTP and CalDAV beside the APIs, the CLIs' docs pointing at the shipped client.
4. The test accounts: Pimalaya's grants revoked on the recording account, the seed messages, label, second calendar, contact label and task list in place; each tool run once end to end off camera.
5. The videos: Android's sign-in clip re-filmed and the Android video re-joined; the desktop video (ortie, himalaya, calendula, cardamum, unfog); both unlisted on YouTube.
6. The request: the Data Access page (four scopes, `calendar` replacing the pair, the justifications, both video links), then a reply in the thread saying what changed since 2026-11-11 (a Desktop client joins, `calendar` replaces the pair, the second video) and asking the open points (`tasks` added to a client later; whether each client or the project must need each scope). A scope change mid-review may restart the clock.
7. CASA: the engagement signed on TAC's answer, run in time for 2027-02-12, its letter sent in the thread.
8. Verified: the cap lifted, the recertification date written down (12 months on), providers.md updated; the Android release and the CLIs' docs moved from a client of the user's own to the shipped one.

Microsoft runs beside it all (§6) and gates none of it.

## 8. Open questions for the owner

- Ask in the review thread whether a scope already approved for the project (`tasks`) can be added to the desktop client later without a new review.
- Option B still on the table, or is A settled?
- Which of tasks.md §3's Entra items are already done in the portal?
- Should the Android video be refreshed anyway (it shows release 0.2.0)?
