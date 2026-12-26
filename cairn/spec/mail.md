---
cairn: spec
capability: mail
status: current
---

# Mail

Mail is a list of summaries: a pass connects to an account on a few sessions and lists its mailboxes on them side by side, storing every message as an item with its summary and sort key and no body, which is what pimdir's detail ladder calls the meta level. The merged list is one descending scan of the sort key across the mail collections the filter lets through, read a page at a time around the scroll position and sized by a count, so a listing never parses a date and never holds the whole store.

A message rises off that rung by being opened, or by a step of its account (about 50 messages brought whole, older than what it holds) and the body step behind the list, on Wi-Fi only: what was fetched is filed as the item's object, as the bytes the server sent, so the item reaches full and every read after it, offline included, is a read of the store.

Every mailbox but Gmail's and JMAP's runs io-pimdir's sync, on a session of the pass's pool, from its floor: its first pass lists its 50 newest messages, the floor being the `Date` of the 50th by `Date` on IMAP and the oldest `Date` among them elsewhere, and a background fill widens it a chunk of messages at a time toward the account's bound, all of its mail or the last N months on the `Date` header. One LIST names the mailboxes and a few are listed at once, each on its own session, the inbox begun first. A mailbox carrying a `(UIDVALIDITY, HIGHESTMODSEQ)` checkpoint on a QRESYNC server is selected with the QRESYNC parameter, the server streams what moved and what went, and the messages that moved are read for their header fields in the same pass. Anything else is a round: the UIDs `UID SEARCH` finds in the scope, newest first, read 500 at a time by `UID FETCH` for their markers, their size and the header fields pimdir STORAGE Annex A derives a summary from, `Content-Type` among them and no `BODYSTRUCTURE`. The connection ENABLEs CONDSTORE and QRESYNC once when it opens, which RFC 7162 section 3.1 requires before the parameter may be used at all. Every message a page lists arrives named, so it is listed the moment its page lands: there is no probe and no upgrade after the sync. Each page is one write with the round's resume cursor, so a pass cut off resumes below its last page, and only the round's last page retires what it found absent, within the bound; mail outside the bound is never deleted by a sync, only by narrowing the bound.

Four backends answer, told apart by the account's base URL: an IMAP session behind an `imaps://` URL, the RFC 8621 verbs behind the `jmap://` marker, Microsoft Graph behind the `msgraph://` one, the Gmail API behind `google://`. A Graph mailbox is a mail folder named by its path, its mail listed by band with `/messages` filtered on `sentDateTime`, 1,000 messages a page with the summary `$select`, and its changes followed by one message delta link made with no filter, whose first pass names the folder's messages by id once, made by the pass after the first chunk. A JMAP account is stepped through as one account: a step is one `Email/query` over its mailboxes but the trash and the junk, anchored where the last one stopped, each `Email` read once and placed in every mailbox its `mailboxIds` names, and every pass after replays `Email/changes` once from the state read before the first step, each mailbox projecting it. A Gmail mailbox is a label filing mail, its name already a path; the account is stepped through once, its messages read whole 10 to a batch under the account's pacing and placed in every label they carry, and every pass after replays the history from the `historyId` taken before the first step, reading again only the messages that moved. Graph, Gmail and JMAP address a mailbox by the id their roster names, and a session reads the roster the first time it addresses a mailbox it holds no id for, whatever opened it: a pass, a widening, a step of the fill, or a session reopened after its connection died.

The reader can write three things back, all of them into the store: the markers, whether the message has been read, and where it is filed. A fourth thing, a message of their own, does not go into the store at all: it is an action on the store's queue, pimdir's write door for what a process wants done somewhere else, with a mail submission as the standard's own worked example. The outbox is that queue read back.

### Requirement: A row's trailing marks sit on the line they describe
A message row SHALL carry a dot in the gutter before its avatar while unread, lead the sender's line with the replied mark and end it with the time; end the subject's line with its marks read from the edge inwards (a paperclip while it carries an attachment, a star shown only while it is important); and name the mailbox and account on the third line. The star SHALL be a mark, filled in yellow whatever the theme's accent and edged in ochre on the light theme, not a button. A row whose body is not on the phone SHALL step back, its sender and subject in the secondary tone and its avatar at 70%. A hairline SHALL part the rows of one card.

#### Scenario: A row with a long subject
- GIVEN a subject wider than the row
- WHEN it is drawn
- THEN it ellipsizes and its marks keep their place at the end of that same line

#### Scenario: A row with markers
- GIVEN an unread message that was replied to, marked important and carrying an attachment
- WHEN it is drawn
- THEN the dot stands in the gutter before the avatar, the sender's line opens with the replied mark and ends with the time, and the subject's line ends with the yellow star and the paperclip

### Requirement: A mailbox with a role is shown under the role's name
Wherever a mailbox is named to the reader (a row, the reader, the filter page, deleted items), a mailbox whose source states a role a chip names (inbox, sent, drafts, trash, junk, archive) SHALL be shown under that chip's name in the reader's language, and any other under its own name. Servers name those mailboxes in their own words, IMAP's `INBOX` and Gmail's system labels `SENT`, `DRAFT`, `TRASH` and `SPAM` among them. The name the server knows the mailbox by stays its address.

#### Scenario: Gmail's sent mail
- GIVEN a Gmail account, whose sent mail is the system label `SENT`
- WHEN one of its messages is listed on a phone set to French
- THEN its row names the mailbox *Envoyés*

### Requirement: The mail list narrows what it shows
The mail list SHALL list every stored message of every mailbox the filter lets through, and SHALL offer a search over every field of the message, its body included, through the search index, the sender and subject match kept beside it, the role chips, an unread chip and an attachments chip, all answered by the store and its index over every stored message. None of these SHALL sync by itself: opening a mailbox, or turning a chip on, shows what the store holds. A pull while a role chip is on SHALL sync that role's mailboxes of the shown accounts alone; otherwise what syncs is what the filter ticks.

#### Scenario: Unread only
- GIVEN read and unread mail in two accounts
- WHEN the unread chip is on
- THEN the list shows both accounts' unread messages and nothing else

#### Scenario: The trash opened
- GIVEN a Gmail account whose trash was never listed
- WHEN the Trash chip is chosen
- THEN nothing syncs, and the list shows what the phone holds in it

### Requirement: The mail list selects
A long press on a message SHALL start a selection holding it, and while one runs a tap SHALL add or remove a message rather than open it. The bar SHALL then carry the count, read or unread, star or unstar, delete after asking, and select-all, each over the whole selection, a toggle going the way that changes something. The selection SHALL be keyed by store id, and select-all SHALL select what the list's query lets through, read whole only when the bar acts on it. Back SHALL clear the selection.

#### Scenario: Starring three messages
- GIVEN three messages, one of them starred
- WHEN they are selected and the bar's star is pressed
- THEN all three are starred

### Requirement: An extension is enabled before it is used
A connection SHALL ENABLE CONDSTORE and QRESYNC when it opens, where the server advertises them, RFC 7162 section 3.1 requiring it before a SELECT may carry the QRESYNC parameter. QRESYNC SHALL be used only on a connection whose `ENABLED` answer named it, compared without regard to case: a server answering ENABLE with a bare `OK` enabled nothing, and its `HIGHESTMODSEQ` moves with nothing listed under a QRESYNC SELECT (iCloud). A refused ENABLE, or one naming no QRESYNC, SHALL forget the capability rather than fail the connection, every listing after taking the full round, and a QRESYNC select the server refuses anyway SHALL fall back to a full round.

#### Scenario: iCloud
- GIVEN a server advertising QRESYNC that answers `ENABLE` with a bare `OK`
- WHEN a mailbox is listed again
- THEN the listing is the full round, no SELECT carrying QRESYNC, and a message arrived since is listed

#### Scenario: A second pass over a mailbox
- GIVEN a mailbox synced once against a QRESYNC server
- WHEN it is synced again
- THEN the select carries the parameter and the server accepts it

#### Scenario: A server that advertises it and refuses it
- GIVEN a server that answers the parameter with a protocol error
- WHEN a mailbox is enumerated
- THEN the mailbox is enumerated whole and the pass carries on

### Requirement: A sync skips what the filter hides
A mail pull, the drawer's sync and a background run SHALL reconcile the mailboxes the filter ticks and SHALL NOT reconcile a mailbox it unticks, nor drain an outbox it unticks; a pull SHALL also skip the accounts the filter hides, the drawer's sync and a background run taking every account that is on. A pull under a role chip SHALL reconcile that role's mailboxes of the shown accounts, ticked or not, and nothing else.

#### Scenario: A hidden mailbox
- GIVEN a mailbox unchecked in the filter
- WHEN the mail list is pulled down, or the drawer's sync runs
- THEN the mailbox is still offered by the filter, and nothing in it is read or pushed

#### Scenario: A pull under the Trash chip
- GIVEN the trash unticked and the Trash chip on
- WHEN the mail list is pulled down
- THEN the shown accounts' trashes are reconciled, and no other mailbox

### Requirement: A mail sync pushes no body
A mail sync SHALL NOT push content: a message is immutable once sent, and a body the reader stored SHALL NOT be read as an edit. A marker staged on an opened message SHALL be pushed as a marker.

#### Scenario: Flagging an opened message
- GIVEN a message whose body was stored by opening it
- WHEN it is flagged and mail is synced
- THEN the push is a `setFlags`, and the server is flagged

### Requirement: A recipient is a chip
Each address field of the composer SHALL hold one removable chip per recipient. A separator (comma, semicolon, space), the keyboard's next action or leaving the field SHALL turn what was typed into chips, and backspace on an empty input SHALL take the last chip back into it.

#### Scenario: A pasted list
- GIVEN `a@x.org, b@y.org` pasted into the To field
- THEN two chips are shown, and the message is addressed to both

### Requirement: A message's markers can be written
The app SHALL write the `\Seen`, `\Answered` and `\Flagged` markers of one message in the store, and the next sync SHALL push the difference between the staged set and the set the source last agreed on, so a keyword the app does not model is never replaced. The markers are named the IMAP way whichever backend answers, JMAP's keywords mapping onto the same three (RFC 8621 section 4.1.1). On Graph `\Seen` is `isRead` and `\Flagged` the follow-up flag; Graph keeps no answered marker, so a Graph message never carries `\Answered` and writing one is refused. On Gmail `\Seen` is the absence of `UNREAD` and `\Flagged` is `STARRED`, with no answered marker either.

#### Scenario: Marking a message read
- GIVEN a message the store holds without `\Seen`
- WHEN the reader marks it read
- THEN the stored placement carries `\Seen` and the list reflects it
- AND the next sync tells the server, over `UID STORE` or `Email/set`

#### Scenario: A keyword the app does not model
- GIVEN a message the server also marks `$junk`
- WHEN the reader flags it and the sync pushes
- THEN only `\Flagged` is added and `$junk` is left alone

#### Scenario: The server refuses
- GIVEN a server failing the write, for no rule the change breaks
- WHEN the sync pushes the marker
- THEN the failure is reported and the marker stays staged for the sync that follows

#### Scenario: The server refuses the change as it stands
- GIVEN a server refusing the write for a rule the change breaks (A mail push refused as it stands is held)
- WHEN the sync pushes the marker
- THEN the change is held and logged, and the mailbox's sync goes on

### Requirement: Opening a message marks it read
Opening a message SHALL mark it read in the store, once its body has arrived, and the next sync SHALL push it. The fetch itself SHALL NOT: it asks for `BODY.PEEK[]`, so a read that failed leaves the message unread.

#### Scenario: Opening an unread message
- GIVEN an unread message
- WHEN the reader opens it and the body arrives
- THEN it is marked read in the store, and on the server by the next sync

#### Scenario: The body never arrives
- GIVEN an unread message whose fetch fails
- WHEN the reader closes it
- THEN it is still unread

### Requirement: A message is deleted into the account's trash
Deleting a message outside the trash SHALL stage a move into the mailbox the account records as its trash: the row SHALL leave its mailbox and show in the trash at once. The next sync SHALL relocate it as staged: on IMAP with MOVE, or where the server implements no MOVE with COPY and `\Deleted`, then `UID EXPUNGE` where it announces `UIDPLUS`; on Graph into the folder Graph names `deleteditems`, recognised by id when the roster is read; on Gmail with `messages.trash`; on JMAP through `mailboxIds`.

Deleting a message in the trash SHALL stage a removal, pushed as a permanent delete: on IMAP `\Deleted` then `UID EXPUNGE` (RFC 4315); on Graph `permanentDelete`; on Gmail `messages.delete`; on JMAP `Email/set` destroy. On an account listed account-wide (Gmail, JMAP), where one id names a message in every mailbox, a removal SHALL take the message out of its mailbox alone while the account holds the same server id live in another mailbox (Gmail's All Mail aside; a Message-ID, which two messages may share, tells nothing): a Gmail label removed, `messages.untrash` out of the trash, `messages.trash` out of `SENT` or `DRAFT` (which Gmail takes no label change of), a JMAP mailbox removed from `mailboxIds`; only a message held nowhere else SHALL be deleted for good. Where an IMAP account records no trash, or the message sits in the trash of an account whose last session announced no `UIDPLUS` (an expunge without it is mailbox-wide), a delete SHALL stage `\Deleted` in place: the row stays, its line saying it is marked deleted, and the toast says so. An account no session recorded yet SHALL read as announcing it. A JMAP account recording none SHALL refuse the delete outright: RFC 8621 has no counterpart to `\Deleted`. Deleting a message still in the outbox SHALL cancel its submission and withdraw its staged sent copy, there being nothing on the server to tell.

On an account listed account-wide (Gmail, JMAP), where one id names a message in every mailbox, the trash row SHALL stay through the sync that relocates it, keeping its body, and SHALL be bound to the server's id by the trash's listing in that same sync when the trash is listed after the move; elsewhere it SHALL come back with the trash's next listing. Until it is bound, a delete for good, a restore or a read marker staged on it, while the move is being pushed too, SHALL wait for that listing, then reach the server against the id the listing binds it to: the create is recorded delivered (pimdir SYNC §2) before the relocation leaves, and what is staged on it is held rather than withdrawn. Once a pass ends, the app SHALL say which mailboxes hold a delete or a move waiting so for the server, each told once, a restart included; a create waiting with nothing staged on it SHALL tell nothing. A JMAP pass, like a Gmail one, SHALL read the account's changes again after it pushes a move, so the trash listed after it lands the message in that pass.

A move meeting a conflict, the message's or its binding's, SHALL be refused by the engine, staging nothing in either mailbox (pimdir SYNC §7): the delete or the move SHALL fail with the error dialog every refused write of a message shows, the message staying where it is.

Deleting SHALL ask first, from the reader and from a selection alike. Where the delete removes messages for good and the phone holds no body of some of them, the question SHALL say how many: Deleted items keeps only what was stored, so those cannot be restored, and it SHALL say that opening them or downloading the trash keeps them restorable.

#### Scenario: An account with a trash
- GIVEN an account recording a mailbox marked `\Trash`
- WHEN a message is deleted
- THEN the row leaves the list and shows in the trash at once

#### Scenario: A Gmail delete through the sync that pushes it
- GIVEN a Gmail account and a message deleted from the inbox
- WHEN a sync pushes the move and lists the trash after it
- THEN the trash row stays, bound to Gmail's id with its body, and never leaves the trash in between
- AND the next sync moves it there

#### Scenario: A Gmail trash row acted on before its listing
- GIVEN a Gmail message deleted from the inbox, the sync pushing the move not listing the trash
- WHEN it is deleted for good or restored from the trash, or was opened before the delete
- THEN the sync listing the trash deletes it, restores it or marks it read on Gmail, and it does not come back

#### Scenario: A Gmail delete the trash listed first
- GIVEN a Gmail message deleted from the inbox, the trash's listing naming it before the inbox pushed the move
- WHEN the inbox pushes its removal
- THEN the inbox label is removed and the message is never deleted for good

#### Scenario: Emptying a trash never opened
- GIVEN a selection of 12 messages in the trash, 9 of them never opened
- WHEN delete is pressed
- THEN the question says 9 of them are not on this phone and cannot be restored once deleted

#### Scenario: A message already in the trash
- GIVEN a message in the trash of a server announcing `UIDPLUS`
- WHEN it is deleted
- THEN the next sync expunges that one message, and no other

#### Scenario: An IMAP account with no trash
- GIVEN an account recording none
- WHEN a message is deleted
- THEN `\Deleted` is staged where it is, the reader is told so, and the row stays, marked deleted

#### Scenario: A JMAP account with no trash
- GIVEN a JMAP account recording none
- WHEN a message outside a trash is deleted
- THEN the delete is refused saying so, and nothing is staged

#### Scenario: A trash the filter leaves unticked
- GIVEN an IMAP account whose trash is unticked and was never listed
- WHEN a message is deleted from the inbox
- THEN it shows in the trash at once, and the next sync of the inbox moves it into the trash on the server, the trash still not listed (MailMoveTest `aDeleteIntoATrashNeverListedIsStagedAndPushed`)

### Requirement: A mail account carries where it submits and where its trash is
A mail connection SHALL carry the endpoint mail is submitted through, beside the one it is read from, chosen in the connection flow from what discovery turned up or from what was entered by hand, and stored with it. Implicit TLS only: this client has no STARTTLS step, and driving a `starttls` endpoint as if it were implicit would hand a message over in the clear rather than fail. Every other domain carries none, and so does a mail account reading over JMAP, or whose sending was switched off. The sending question, headed Submission, SHALL be asked only once mail is read over IMAP, discovered or typed, or over Graph, and its rows SHALL follow that choice: IMAP reading is offered the SMTP servers, one row per server and sign-in method as the reading rows are, those reading the same collapsed and only those signing in the way mail does offered, since sending reuses its credential, and manual entry, Graph reading Graph alone, Gmail reading Gmail alone, and both the row for not sending. A Graph or Gmail account sending SHALL carry its own `msgraph://` or `google://` base as its submit endpoint.

The account SHALL also record the mailbox the server marks `\Trash` (RFC 6154), refreshed by every mail sync from the roster the LIST builds, and whether its last session can expunge one message alone (`UIDPLUS` on IMAP, always elsewhere), so a delete decides between a move, a delete for good and a marker with no round trip.

#### Scenario: An address that publishes both
- GIVEN an address whose discovery turns up IMAP and SMTP
- WHEN the mail domain is connected over IMAP with sending on
- THEN the account stores both endpoints

#### Scenario: An account stored before submission existed
- GIVEN an account connected by an earlier version
- WHEN it is read back
- THEN it carries no submit endpoint, and is not offered as a sender until one is entered in its settings

#### Scenario: A roster that found a trash
- GIVEN a server marking one mailbox `\Trash`
- WHEN the account is synced
- THEN that mailbox is recorded, and read back with no network to ask

### Requirement: A message is composed to RFC 5322
The app SHALL compose a message from the composer's fields: `Date`, `Message-ID`, `From`, `To`, `Cc`, `Bcc`, `Subject`, a reply's `In-Reply-To` and `References`, and a `text/plain; charset=utf-8` body, or for a rich message using formatting a `multipart/alternative` of that part and its `text/html` one. Header lines SHALL fold at 78 columns, `References` one msg-id per line, a header value carrying anything outside US-ASCII SHALL be encoded as RFC 2047 words, and the body SHALL be quoted-printable with no line past 76. Composing SHALL reach no server: it is a function of the fields alone.

#### Scenario: A subject in two scripts
- GIVEN a subject mixing ASCII words and accented ones
- WHEN it is composed
- THEN the accented run is one or more encoded words and the ASCII words stay readable
- AND a run split across two encoded words carries its own spaces, RFC 2047 section 6.2 having a decoder drop the whitespace between them

#### Scenario: A blind copy
- GIVEN a draft naming a blind copy
- WHEN it is composed
- THEN the message carries it in a `Bcc` header, which RFC 5322 section 3.6.3 provides for a message prepared for sending

### Requirement: The reader replies and forwards
The reader SHALL offer Reply and Forward in its bar (The reader leaves the page to the message). Reply SHALL answer everyone on it: the sender, and every other address in its `To` and `Cc`, the account's own left out; a message the account sent itself answers its recipients. The reply SHALL be sent from the message's account, carry the subject behind one `Re:`, quote the text under a line naming who wrote it and when, and carry `In-Reply-To` and `References` built from the `Message-ID` and `In-Reply-To` the store keeps for the message. Once queued, it SHALL mark the parent `\Answered` where the backend keeps that marker. Forward SHALL open on no recipient, the subject behind one `Fwd:`, and the message's headers over its text; the attachments stay behind.

#### Scenario: Replying to a message with a copy
- GIVEN a message from Ada to the account and Bob, copying Carol
- WHEN Reply is pressed
- THEN the composer goes to Ada and Bob, copies Carol, and the account's own address is on neither line

### Requirement: The reader leaves the page to the message
The reader SHALL give the page to the message: the subject on at most two lines with no star beside it, the mailbox and account under it, then a sender card folded by default to the avatar, the sender and how long ago it was sent. A tap on the card SHALL unfold the recipients, the exact date and the Linked badge, and another fold them away. Only the card's text SHALL scroll sideways when an address runs past it, the avatar staying put. Every action on the message SHALL sit as an icon in the bar, from left to right: delete, move, copy, flags, forward and reply, the flags icon in the star's ochre, yellow on the dark theme, while the message is important. A message in the outbox SHALL offer delete alone, and reply standing for *Send again* when its submission may have gone.

The flags icon SHALL open a dialog ticking the markers the message carries, read and important, and answered where the backend keeps that marker, each change staged as a marker write (A message's markers can be written).

An HTML body SHALL fit the screen's width, reflowed where its layout allows and shrunk to fit where it does not, so it never scrolls sideways, and SHALL zoom on a pinch. A plain body SHALL wrap to the width, and a pinch SHALL scale its text.

#### Scenario: Reading a wide newsletter
- GIVEN an HTML message laid out 800 pixels wide
- WHEN the reader opens it
- THEN it shows whole across the width, scrolls only up and down, and a pinch zooms into it

### Requirement: A message is moved or copied
Move and copy SHALL list the message's account's mailboxes under the names the list shows, all but the one it is in, the outbox and Gmail's All Mail, and SHALL stage, in the store alone, a move or a copy into the one picked. A move SHALL show the message in its new mailbox at once and leave the reader; a copy SHALL keep it where it is and show it in both. The next sync SHALL carry a move out as deleting into the trash does (A message is deleted into the account's trash), and a copy as a server-side copy with no body uploaded: IMAP `UID COPY`, a Graph `copy`, a Gmail label added, a JMAP mailbox added to `mailboxIds`. Gmail takes no label change naming its `SENT` or `DRAFT` (400 "Invalid label", any `messages.modify` naming either): a move into or out of either, but a move out into the trash, and a copy into either SHALL be refused before any request, with a reason naming Gmail, and held as a refused push is (A mail push refused as it stands is held); a move out of either into the trash, and a removal from either, SHALL go through `messages.trash`. A copy out of either adds the target label alone and is carried out.

#### Scenario: A Gmail sent message moved to a label
- GIVEN a message in a Gmail account's Sent
- WHEN it is moved to a label and the account syncs
- THEN no request reaches Gmail for it, and the move is refused with a reason naming Gmail

#### Scenario: Copying a message
- GIVEN a message in the inbox
- WHEN the reader copies it to Archive
- THEN it shows in both at once, and the next sync copies it on the server without uploading it

### Requirement: A message is sent through an outbox
Submitting SHALL compose the message on the device and stage it as one action on the store's queue: the app's own `submit` kind, a versioned payload naming the sender and what a listing draws, and the composed message written to the blob directory and pinned by the enqueue, all in the one transaction the standard prescribes for a producer. The payload carries the subject and the date because a waiting message is not an item and has no summary row beside it, and parsing a message to draw a list is what the sort key exists to avoid.

The queued actions of an account SHALL be shown as its outbox, above everything the store synced, and discarding one SHALL cancel its row and release its pin, there being nothing anywhere to tell. A parked one SHALL be shown too, saying it was refused rather than that it is waiting: a message the sender wrote is not something to drop quietly.

The waiting messages SHALL be filed under each account's own *Outbox*, which the filter page SHALL offer first among the account's mailboxes, so they can be shown alone or hidden like any mailbox.

#### Scenario: Composed with no network
- GIVEN no network
- WHEN a message is sent
- THEN its action is queued, the message shows as pending, and the composer closes

#### Scenario: A refresh over it
- GIVEN a message waiting to be sent
- WHEN the account's mailboxes are re-listed
- THEN it is still there, a queue row being no collection's to replace

#### Scenario: Discarding one
- GIVEN a queued message
- WHEN it is discarded
- THEN its row is cancelled and the body it pinned is released

### Requirement: A message is submitted and a copy is kept
A sync draining the queue SHALL take an account's pending actions in append order and hand each message's bytes to the account's submit endpoint with the envelope its own address headers name, the `Bcc` among them, that header leaving the bytes on the way out so no copy a recipient receives names a blind one. An SMTP envelope address SHALL go out as RFC 5321 spells it, checked by io-smtp, a local part given bare that needs quotes (`john doe`) quoted; one that is no address, a line break in it included, SHALL park the row with what is wrong before any command carries it, no later attempt spelling it better. A Graph or Gmail account SHALL hand the bytes, `Bcc` still in them, to `sendMail` or `messages.send` on the session it reads from: the API reads the recipients off the headers, keeps the blind ones from the recipients, and files the sent copy itself, in `Sent Items` or under `SENT`. A refusal for good is a 400, 403, 404, 413 or 422 there.

The submission SHALL file no copy itself: the copy is the create staged in the sent mailbox beside it (A sent message is in Sent at once), carried out by a push of its own. On IMAP that push SHALL `APPEND` the message as composed, already `\Seen`, its `Bcc` kept as the sender's record of whom it went to, and SHALL wait while the submission is queued or parked: a copy filed for a message that was not sent is a lie the sender reads as a sent message. A copy that could not be filed SHALL stay pending for the next sync and SHALL NOT be a reason to submit again. An account marking no sent mailbox SHALL send anyway, with no copy staged.

The row SHALL be removed by cancelling it once the message has been handed over, and never claimed before: a submission's effect is not a store mutation, so there is nothing to apply, and a claim that deleted the row before the server accepted the message would lose the message. A row SHALL be noted on the device as being handed over before the handover and until its verdict is recorded: a drain finding a row still noted, the app having stopped between the two, SHALL park it as uncertain rather than send it again, and a failure after the handover SHALL NOT send it again either (A send that may have gone waits for the user), and an SMTP `QUIT` failing after the message was accepted SHALL NOT fail the send.

A submission the server refuses for good, which is a 5yz reply (RFC 5321 section 4.2.1) naming no sending limit, SHALL park the row with what the server said, the recipient named when the refusal is one recipient's, counted as one attempt, shown as failed to send and never retried on its own; the drain SHALL carry on to the rows behind it. A refusal for a rate or a quota, a 429 or a 403 naming one that the retries outlasted or a daily quota, SHALL NOT be one for good: the row SHALL stay pending for the next drain. Nor SHALL an SMTP 5yz naming a sending limit, by its enhanced code (Gmail's `5.4.5`, Microsoft's `5.1.90`, `5.7.232`, `5.7.233`, `5.7.236`) or its wording (a submission quota, a sending limit exceeded, a daily limit for message recipients, rate limited): it SHALL leave the row pending and stop the drain, as any other failure does. An SMTP session a send failed on SHALL be ended, `QUIT` sent where the server answered, and its connection dropped, so the next send opens its own: left open, the next send would wait for a greeting on a connection waiting for a command. An uncertain one SHALL be parked as such and stop the drain. Any other failure SHALL count an attempt, leave the row pending and stop the drain, the usual cause being that there is no network and the next message would fail too. An action of a kind this app does not carry out SHALL be left pending and untouched, its attempts unbumped.

#### Scenario: The next sync
- GIVEN a queued message and an IMAP account with a submit endpoint and a `\Sent` mailbox
- WHEN the sync drains the queue and pushes
- THEN it is handed over, the row is cancelled, and the staged copy is appended to the sent mailbox

#### Scenario: A submission the server refuses
- GIVEN a server answering the envelope with a 5yz reply
- WHEN the sync drains the queue
- THEN nothing is appended anywhere, the row is parked carrying the error, and the message shows as failed to send

#### Scenario: One recipient the server refuses
- GIVEN a message to two recipients, the server answering the `RCPT TO` of `bob@example.org` with a 550
- WHEN the sync drains the queue
- THEN the message reaches nobody, and the parked row's error names `<bob@example.org>`

#### Scenario: An address that is none
- GIVEN a queued message one of whose recipients is `bob@exa mple.org`
- WHEN the sync drains the queue
- THEN no command carries the address, the row is parked saying it is not an email address, and the rows behind it are handed over

#### Scenario: One refusal among several
- GIVEN two queued messages over one SMTP connection, the first of which is refused at its `RCPT TO` with a 550
- WHEN the sync drains the queue
- THEN the second is still handed over, on a session of its own

#### Scenario: A daily sending limit
- GIVEN a server answering `550 5.4.5 Daily user sending limit exceeded`
- WHEN the sync drains the queue
- THEN the message stays queued for a later drain, not parked

#### Scenario: No network
- GIVEN a queued message and no network
- WHEN the sync drains the queue
- THEN the attempt is counted, the message stays queued, and the drain stops there

#### Scenario: The copy cannot be filed
- GIVEN a submission the server accepted and a `\Sent` mailbox that refuses the `APPEND`
- WHEN the sync pushes the copy
- THEN the submission's row is cancelled anyway, nothing offers the message again, and the copy stays pending for the next sync

### Requirement: An opened message is stored and read back
The app SHALL store an opened message as its item's object, as the bytes the server sent, and SHALL render a later open from the store without reaching the network, whether the body was stored by an open or by the body step. Fetching SHALL happen only for a message the store does not hold.

#### Scenario: The same message twice
- GIVEN a message opened once
- WHEN it is opened again
- THEN it renders from the store, with no request

#### Scenario: A message never opened
- GIVEN a message the store holds at meta
- WHEN it is opened
- THEN the message is fetched, stored, and rendered from what was stored

#### Scenario: Offline
- GIVEN a stored message and no network
- WHEN it is opened
- THEN it renders

#### Scenario: Downloaded in the background
- GIVEN a message whose body the body step stored
- WHEN it is opened with no network
- THEN it renders

### Requirement: A message body is read through the bridge
The bridge SHALL read the RFC 5322 source of messages into files (`fetchMessageSources`), and SHALL turn a stored source into what the reader draws with no network access (`parseMessage`, `parseMessageFile` from the stored file). A JMAP account SHALL read that source by downloading the message's blob (RFC 8620 section 6.2), an IMAP one by fetching it with `BODY.PEEK[]`, streamed. A Graph account SHALL read it as the MIME Graph serves at `messages/{id}/$value`, a Gmail one as the `raw` format of the message. No message SHALL cross the bridge as a string.

#### Scenario: A JMAP message
- GIVEN a JMAP account
- WHEN a message is opened
- THEN its `blobId` is read and the blob downloaded
- AND the reader renders the same shape it renders an IMAP message from

#### Scenario: A message of 100 MB
- GIVEN an IMAP message of 100 MB not on the phone
- WHEN it is opened
- THEN it is streamed into a file, filed in the store and rendered from it

### Requirement: Mail signs in with a token
An IMAP or SMTP connection whose credential is an OAuth token SHALL authenticate with SASL `XOAUTH2`, the user being the one its URL names. A mail connection signed in through a browser grant SHALL carry the address as that user, on the endpoint it reads from and on the one it submits to. A token IMAP refuses SHALL be renewed once, as an HTTP backend's 401 is. A JMAP request the server refuses whole with a problem of the JMAP error namespace (RFC 8620 section 3.6.1) SHALL answer with its HTTP status as a refusal with no such body does, so its 401 renews the token too.

#### Scenario: A Microsoft mailbox
- GIVEN mail connected through a Microsoft grant
- WHEN a pass opens the mailbox
- THEN the session authenticates with `XOAUTH2` as the address

### Requirement: Submission speaks STARTTLS
An `smtp://` submission endpoint SHALL be upgraded to TLS with `STARTTLS` before anything is authenticated or sent, and SHALL be refused when the server sends anything past its `220` reply.

#### Scenario: Port 587
- GIVEN a submission endpoint on port 587 with STARTTLS
- WHEN a message is submitted
- THEN the session is encrypted before `AUTH`, and nothing goes over the plain socket but `EHLO` and `STARTTLS`

### Requirement: A message's date is its Date header
A message's date SHALL be its `Date` header, which pimdir STORAGE Annex A.1 stores and sorts mail by, on every backend: the header itself on IMAP and Gmail (asked for among the metadata headers) and on Graph (among `internetMessageHeaders`), `sentDateTime` on a Graph row listing no header field, and on JMAP the `Date` field of the raw `headers` it lists. A message with no date SHALL be stored with none, never with its reception time in its place.

#### Scenario: A message received late
- GIVEN a message sent at 08:00 and received at 08:05
- WHEN its mailbox is synced
- THEN the message's date is 08:00

### Requirement: An HTTP sync rides out throttling
Every HTTP backend (Graph, Gmail, Google Calendar and People, CalDAV, CardDAV, JMAP) SHALL send a request again when the server answers 429, 503, or 403 with Google's `rateLimitExceeded` or `userRateLimitExceeded`, after the `Retry-After` the server named or the instant Google's message names (`Retry after …`), or else after an exponential back-off with jitter from about a second. A 503 SHALL be retried only for an idempotent method (GET, HEAD, OPTIONS, TRACE, PUT, DELETE, PROPFIND, REPORT): a gateway may answer it after the server behind did the work, so any other request SHALL take the 503 as its answer. Only an answer naming a per-minute quota (`Quota exceeded for quota metric … per minute per user`) SHALL wait longer: until the next minute, except on Gmail, whose quota refills by the second, where it SHALL wait 2 s, then a second more each time up to 5 s, never to the next minute and without holding the account's pacing; a rate or concurrency refusal (`Too many concurrent requests for user`, `User-rate limit exceeded`) SHALL NOT. An answer naming a daily quota SHALL NOT be retried. The waiting SHALL be bounded per request and per native call, a `Retry-After` past the bound SHALL NOT be waited, and past the bound the throttled answer SHALL fail the request as any error does. An answer whose end cannot be told SHALL NOT be retried. Every wait SHALL be logged at debug with the answer's status and reason. A wait SHALL be cut short when the app stops the work: the background job told to stop by the system cuts every wait on every thread until its run ends, without interrupting anything, and the app closing interrupts the threads waiting, the interrupt kept for the caller so every later wait of that thread is cut too. The throttled answer then fails the request at once, as one past the bound does, and a Gmail pacing wait fails before its request is sent.

#### Scenario: A stop during a wait
- GIVEN a CardDAV server answering 503 with `Retry-After: 20`
- WHEN the job is told to stop a second into the wait
- THEN the request fails with the 503 at once and is not sent again

#### Scenario: Graph asks for a pause
- GIVEN a Graph request answered 429 with `Retry-After: 2`
- WHEN the bridge reads the answer
- THEN it waits two seconds and sends the request again, and the sync goes on with the answer to that

#### Scenario: Gmail's concurrency limit
- GIVEN a Gmail read answered 429 `Too many concurrent requests for user`
- WHEN the bridge reads the answer
- THEN it sends the read again within a second or two, never waiting for the next minute

#### Scenario: Gmail's minute quota
- GIVEN a Gmail request refused twice for its per-minute quota
- WHEN the bridge reads the answers
- THEN it waits 2 s, then 3 s, and sends it again

#### Scenario: A server that keeps throttling
- GIVEN a server answering 503 to every request
- WHEN a sync pass reaches it
- THEN the request fails with the 503 within the bound, and the pass reports it as it reports any error

#### Scenario: A gateway's 503 to a send
- GIVEN a Graph `sendMail` answered 503
- WHEN the bridge reads the answer
- THEN it does not send the message again, and the send is uncertain

### Requirement: Gmail is paced below its quota
Gmail API requests SHALL be paced per account, every worker, the body step and the reader sharing the account's pacing, each request costing its documented units (a `messages.get` 20) and a batch the units of every call it carries: near 1,000 units a second with a burst of one batch, within a per-minute ceiling of four fifths of the documented 6,000 units per user, the units and rates kept in one place beside the 5 units against 15,000 a minute measured on 2026-10-10. Messages SHALL be read 10 to a batch, one batch of an account at a time: the calls of a batch run side by side at Gmail, whose per-user concurrency limit is what binds. Within a batch, a read refused for concurrency or left unanswered SHALL be put back into the next batch, sent after 1 to 2 s with jitter; one refused a per-minute quota SHALL be put back after 2 to 5 s, more each time; a daily quota SHALL stop the read. A request someone waits on, a message being opened, SHALL take no slot behind the background requests, which wait for it, and SHALL draw on the fifth of the minute's quota the ceiling leaves. Every pacing wait SHALL be logged at debug.

#### Scenario: A step's reads
- GIVEN a step reading 50 Gmail messages
- WHEN it runs
- THEN they go out in batches of 10, one at a time, and a read refused for concurrency rides the next batch

### Requirement: A mailbox is stored whole
A mail round SHALL list every message of a mailbox within its scope (its floor, within the account's bound), newest first in the source's own recency order, a page at a time (500 UIDs per IMAP `UID FETCH`, 1,000 per Graph `/messages` page, 500 ids per Gmail `messages.list`, 500 per JMAP `Email/query` capped by the server's `maxObjectsInGet`), each page landing in one write. Every message a page lists SHALL arrive named by the summary and sort key of pimdir STORAGE Annex A read in the listing itself, with no body: IMAP from `FLAGS`, `RFC822.SIZE` and the header fields Annex A reads, `Content-Type` among them and no `BODYSTRUCTURE`; Graph from the summary `$select`, or for a delta's member the store does not bind, from that `$select` read by id; JMAP from `Email/get`'s raw `headers` (A JMAP message is named from its header bytes). A Gmail round, which a history Gmail no longer holds or a label new to the store opens, SHALL list the label's ids received since the oldest reception the account holds, named by their markers alone (the unread and starred labels' ids), the store keeping the summary it holds and reading by metadata only the members it holds in another mailbox or that arrived ahead of every message it holds, never one read per held message. An interrupted round SHALL resume from the cursor its last landed page left, and a cursor the source refuses SHALL restart the round. A round's last page SHALL retire only what it found absent within its scope; mail outside it SHALL never be deleted by a sync. The chunks and the fill (A mailbox is listed a chunk at a time, Older mail fills in behind) SHALL bring a mailbox whole within the account's bound, except on Gmail and JMAP, whose steps decide what it holds.

#### Scenario: A first pass over a large mailbox
- GIVEN an IMAP mailbox of 100k messages and an empty store
- WHEN it is synced
- THEN its newest chunk is listed with its subject, sender and date before the first sync ends
- AND the rest is listed behind it, a chunk at a time

#### Scenario: An interrupted first pass
- GIVEN a round cut off after its first page
- WHEN the mailbox is synced again
- THEN it resumes below the last landed page rather than from the top

#### Scenario: A bounded account
- GIVEN an account bounded to the last 6 months
- WHEN it is synced and filled
- THEN older messages are neither fetched nor listed, and none already stored is deleted

#### Scenario: An expired Gmail history
- GIVEN a Gmail account whose history Gmail no longer holds
- WHEN a pass opens a round over its inbox
- THEN the inbox's ids are listed with their markers, and no message the store holds is read again

### Requirement: An account bounds its mail
An account's settings SHALL offer to sync all of its mail or the last 1, 3, 6, 12 or 24 months, the floor being the first day of the month that many months back, on the `Date` header (a message with no usable date in every scope). A mailbox's floor SHALL never go below its bound: its account's, or none for a mailbox kept whole or an account set to whole mailbox. A chunk reaching past the bound stops at it, and a mailbox whose floor is the bound is whole. A provider's received-date filter SHALL only narrow a listing, two days below the floor (IMAP `SENTSINCE` one day below). A Graph or JMAP band SHALL be listed from its floor alone, never below a ceiling on the provider's date (Graph's `sentDateTime`, JMAP's `receivedAt`): a message is submitted and received after its `Date`, often long after, so a ceiling on those dates would miss a member its `Date` puts in the band, which no round lists then. A Graph band's later pages still resume below the oldest `sentDateTime` reached (A Graph mailbox keeps one unfiltered delta link), and a widening lists again what the mailbox holds above the band, which the store binds already. Widening the bound SHALL have the fill carry on below the old floor, chunk by chunk. Narrowing it SHALL collect the stored messages dated below the new floor that owe nothing to the server, their mailboxes keeping them there, except in a mailbox kept whole.

#### Scenario: Narrowing to a year
- GIVEN an account syncing all of its mail
- WHEN its bound is set to the last year
- THEN the messages older than that leave the store, except one with a change not pushed yet or one in a mailbox kept whole
- AND nothing is deleted on the server

#### Scenario: Widening again
- GIVEN that account
- WHEN its bound is set back to all mail and the app stays open on an unmetered network
- THEN the older messages are listed again, a chunk at a time

#### Scenario: A message submitted after its date
- GIVEN a Graph mailbox listed down to 50 hours back, holding a message dated 70 hours back whose `sentDateTime` is 20 hours back
- WHEN it is widened down to 100 hours back
- THEN the band lists it

### Requirement: The mail list loads lazily
The mail list SHALL hold only the rows near the scroll position, read a page at a time from the store and the far pages evicted, sized by a count of what the filter, the chips, the search and the list's floor let through, with a placeholder row while a page loads. It SHALL place its day headers from one count per day, without loading rows. The messages waiting to go out SHALL stay on top, outside the paged query. Search, the chips and the unread badge SHALL be conditions of the store's query, search and the badge covering every stored message. A list showing the store SHALL redraw as a pass's pages land.

#### Scenario: Scrolling to old mail
- GIVEN 100k stored messages in one mailbox listed whole
- WHEN the list is flung to its end
- THEN the oldest message is shown, and memory holds a bounded number of rows

#### Scenario: Searching old mail
- GIVEN a message from three years ago, stored
- WHEN its sender is searched with no network
- THEN it is found

### Requirement: A listing's text is decoded before it is stored
A subject and a sender's name a listing reads SHALL be stored with their RFC 2047 encoded words decoded, through io-pimdir's Annex A derivation of the header fields the listing read, Graph's `internetMessageHeaders` among them; JMAP hands the decoded value over already, as Graph does for a row listing no header field. A value carrying no encoded word SHALL be stored as it came.

#### Scenario: A subject in another script
- GIVEN a message whose subject the sender wrote as encoded words
- WHEN its mailbox is listed
- THEN the list row shows the subject, not `=?UTF-8?B?...?=`

### Requirement: The attachment mark is corrected by the body
A listing SHALL mark a message as carrying an attachment from the source's own flag where it states one (Graph `hasAttachments`, JMAP `hasAttachment`), else when its top-level `Content-Type` is `multipart/mixed`. Opening the message SHALL replace that mark with the one the walk of its parts gives.

#### Scenario: A list footer
- GIVEN a `multipart/mixed` message carrying no attachment, listed with a paperclip
- WHEN it is opened
- THEN its row loses the paperclip

### Requirement: A mailbox is listed a chunk at a time
A mailbox's first pass SHALL list its newest messages alone: the scope's floor SHALL be, on IMAP, the `Date` of its 50th newest message by `Date`, and elsewhere the oldest `Date` among the 50 newest the source names (Graph's `$top` ordered by `sentDateTime`), or no floor when it holds fewer, within the account's bound. On an IMAP server advertising `SORT` (RFC 5256), the floor SHALL be read from `UID SORT (REVERSE DATE) UTF-8 SENTBEFORE` a day above the ceiling bounded by `SENTSINCE` 90 days below it, widened to a year then to all mail until 50 dated messages are found; on one without, from a sample of the newest UIDs read for their header fields, 50 then doubled at most four times (800 at most), until the last part read holds no message dated or received at or above the 50th newest `Date` of the sample, the floor that 50th. The sample's floor SHALL then be checked by the round's own `SENTSINCE` search: the messages it names below the sample SHALL be read into the floor when they are 50 or fewer, and otherwise the day holding the 50th newest SHALL be found by halving the days with `SENTSINCE` searches alone, its messages read, so mail appended in rising date order above recent mail cannot pull the floor back to its own dates. A chunk SHALL be a number of messages, never a span of time, and the floor SHALL be all that is kept of it: the coverage of the round that listed it. A pass after the first SHALL list from that coverage, or from the round under way, so it is a delta, once a Graph mailbox's delta link is made (A Graph mailbox keeps one unfiltered delta link). Widening a mailbox SHALL take the next chunk below its floor, the same way below it, and list only the band it lacks, on every backend: no checkpoint is bound to a scope. A Gmail or JMAP mailbox SHALL be neither chunked nor widened: its account's steps bring what it holds.

#### Scenario: A first pass over a large mailbox
- GIVEN a mailbox of 3,000 messages never listed
- WHEN it is synced
- THEN its 50 newest are listed, and its floor is the `Date` of the 50th of them

#### Scenario: An imported message among the newest UIDs
- GIVEN an IMAP inbox whose newest UID is a message dated 2019, received today
- WHEN its floor is read
- THEN the floor is the `Date` of its 50th newest message by `Date`, not 2019

#### Scenario: An import above this autumn's mail, without SORT
- GIVEN a Gmail IMAP inbox whose 300 newest UIDs are imported mail of 2025, each received when dated, above 100 messages of this autumn
- WHEN its floor is read
- THEN the floor is the `Date` of the 50th newest of this autumn's, read from at most 800 headers

#### Scenario: A small mailbox
- GIVEN a mailbox of 20 messages
- WHEN it is synced the first time
- THEN all of them are listed, and nothing is left below its floor

#### Scenario: Widening
- GIVEN a mailbox listed down to its 50th newest message
- WHEN it is widened
- THEN the next 50 below the floor are listed, the band alone

### Requirement: A Graph mailbox keeps one unfiltered delta link
A Graph mailbox SHALL keep one message delta link made with no filter, selecting the id, `sentDateTime`, `isRead` and `flag`, every request asking 1,000 a page (`Prefer: odata.maxpagesize`), so its checkpoint is bound to no scope. `sentDateTime` is the instant the server stamped at submission, which Graph filters on exactly but which need not be the `Date` header a member is in scope by, so a round keeping or dropping a member by it SHALL be narrowed (A narrowed round enumerates its collection). Its mail SHALL be listed by band: a first chunk, a step, a widening and the fill SHALL list only the band they lack by `/messages` filtered on `sentDateTime` (from the floor, below the ceiling), newest first, up to 1,000 a page with the summary `$select`, a page resuming below the oldest `sentDateTime` the pages before reached rather than by `$skip`, and below that second once a whole page of it was listed already. A first chunk SHALL land without waiting on the delta link: the round a later pass opens over the scope the store covers SHALL make it, walking the delta's first pass a page at a time, listing by id and markers the members whose `sentDateTime` lies in the scope, and closing with the link, so what changed or went between the chunk and the link is read there. Under a scope with a bound that round SHALL be narrowed on every page, its last page handing the folder's every id; under an open scope it drops nothing and SHALL NOT be narrowed. A delta SHALL apply a removal whatever the date, drop a change to a message whose `sentDateTime` lies out of the scope, and list one in scope by id and markers alone: a message the store binds keeps its summary, any other one is read by id with the summary `$select`, 20 to a `$batch`. An expired link (410), or one made under a filter by an earlier version, SHALL open the round that makes a new one, relisting no band.

#### Scenario: The first chunk does not wait on the link
- GIVEN a Graph inbox of 50,000 messages never listed
- WHEN the first sync fetches it
- THEN its 50 newest are listed by `/messages` and no delta is asked for
- AND the next pass names the 50,000 by id once and keeps the link

#### Scenario: Widening relists nothing
- GIVEN a Graph inbox listed down to its 50th newest message, its delta link made
- WHEN it is widened three times
- THEN 150 more messages are listed, the band alone each time, and the link is kept

#### Scenario: A change out of scope
- GIVEN a Graph inbox listed down to September
- WHEN a message from March is marked read elsewhere
- THEN the next delta reports it, and nothing is stored

#### Scenario: A message gone before the link
- GIVEN a Graph inbox whose first chunk is listed, its link not made yet
- WHEN a message of the chunk is deleted elsewhere
- THEN the pass that makes the link removes it

#### Scenario: A message with no Date submitted before the scope
- GIVEN a Graph inbox the phone holds, its link not made yet, with a message stating no `Date` whose `sentDateTime` lies before the scope
- WHEN the round that makes the link runs
- THEN the message stays on the phone, the folder's ids naming it

### Requirement: A Graph message is named from its raw header fields
Every Graph read that names a mail member SHALL select `internetMessageHeaders` beside the summary `$select`: a band's `/messages` page, the `$batch` of reads by id that names a delta's members the store does not bind, and a read by id alone. A row listing header fields SHALL be named off them through io-pimdir's Annex A derivation (`derive_meta`), as an IMAP or Gmail message is: the `Message-ID`, `In-Reply-To`, `Subject`, `From`, `To`, `Cc`, `Bcc`, `Date` and `Content-Type` it lists, each from its first entry of that name, the name compared without regard to case, whatever Graph decodes beside them (pimdir STORAGE Annex A.1). The size SHALL stay the MAPI size Graph states and the attachment mark Graph's `hasAttachments`, the top-level `Content-Type`'s only where Graph states none. A row listing no header field, the member left out, empty or `null`, SHALL be named from what Graph decodes, its `internetMessageId` read as a `Message-ID` field is by io-pimdir's `message_id`, its `subject` taken as Graph serves it, its ends trimmed of spaces and tabs, never decoded again: Graph decoded it already, and a subject that literally holds an encoded word (`=?utf-8?q?x?=`) keeps it.

#### Scenario: A commented Message-ID
- GIVEN a Microsoft 365 message whose `Message-ID` field reads `(via <relay@example.net>) <comment-1@example.org> (trailing)`
- WHEN its folder is listed
- THEN the message is keyed `comment-1@example.org`, as IMAP, Gmail and neverest key it

#### Scenario: Fields stated twice
- GIVEN a message stating `Subject`, `From` and `Date` twice
- WHEN its folder is listed
- THEN its subject, sender and date are the first of each

#### Scenario: A row Graph lists no header field for
- GIVEN a draft Graph answers no `internetMessageHeaders` for
- WHEN its folder is listed
- THEN it is named from Graph's `subject`, `sentDateTime` and `from`, and keyed by its `internetMessageId` with comments skipped

### Requirement: The merged list reaches down to its mailboxes' floor
The merged list SHALL show no message older than its floor (An account's frontier is where its steps reached), so no account's or mailbox's older mail is listed while another's of the same days is not on the phone yet; a search SHALL still cover every stored message. While a shown account has more to load, the list SHALL end on its footer (The mail list ends on Load more).

#### Scenario: Two mailboxes at different depths
- GIVEN an inbox listed down to Tuesday and a sent mailbox down to the week before, on an IMAP account whose frontier is earlier
- WHEN the list is scrolled to its end
- THEN it ends at Tuesday, on the footer

### Requirement: A pass takes the inbox first
Every mail pass SHALL take an account's mailboxes in the order of the role each source states: the inbox, the sent mail, the drafts, every other by name, the junk and the trash last, the workers of a pool beginning them in that order. The roles SHALL be stored as pimdir's collection roles (STORAGE section 14): RFC 6154 attributes and `INBOX` on IMAP, RFC 8621 roles, Gmail's system labels, Graph's well-known folders.

#### Scenario: A Graph account
- GIVEN Graph listing *Sent Items*, *Projets* and *Inbox* in that order
- WHEN the account is synced
- THEN *Inbox* is begun first and *Sent Items* second

### Requirement: Older mail fills in behind
After a mail tab's first sync, and on every return to the app or pass after it, every mailbox but Gmail's and JMAP's SHALL widen 500 messages at a time toward its account's bound, with no dialog, the inbox and the sent mail first, a mailbox never listed before one that only lacks older mail, and among them the one holding the most recent floor; a step SHALL widen the next mailboxes in that order side by side, as many of an account as its pool runs. A step SHALL list nothing while the body step has bodies left that it may download now. The fill SHALL run only while the app is in the foreground, on Wi-Fi, and while no other sync runs; it SHALL stop on an error, and SHALL resume from the floors the store covers. A Gmail or JMAP account SHALL NOT be filled: its search beyond what its steps brought is the server's.

#### Scenario: Leaving the app
- GIVEN a fill under way
- WHEN the app goes to the background
- THEN no further chunk is listed, and the next return resumes below the floors reached

#### Scenario: A metered network
- GIVEN a phone on mobile data
- WHEN the app is open
- THEN no chunk is listed until Wi-Fi is back

### Requirement: Each page's time is logged
A mail pass SHALL log, page by page, how many messages a page listed and the time spent on the network, on the JSON this side reads and writes, in the engine, and in the store's loads and writes; and, for each account's run, its wall time against the network time summed over its mailboxes.

#### Scenario: A first round
- GIVEN a debug build
- WHEN a mailbox's page lands
- THEN the log names its count and the four times

#### Scenario: A pass's gain
- GIVEN a debug build
- WHEN an account's mailboxes have all landed
- THEN the log names how many ran on how many sessions, the wall time and the network time summed

### Requirement: An account's mailboxes sync side by side
A mail pass and the background fill SHALL run an account's mailboxes concurrently on a pool of sessions, four for Graph and JMAP, three for IMAP, two for Gmail, each worker on a session of its own that no other worker uses while it runs, the workers taking the mailboxes in the pass's order. A step, the first sync's included, SHALL run on the account's one session. Every storage load, lookup and write SHALL be answered by one writer at a time, so only the network overlaps. A mailbox that fails SHALL leave the others running, the pass reporting the first failure, but for a mailbox the server refuses to open (A step and a pass skip a mailbox the server refuses to open).

#### Scenario: A pass over twelve mailboxes on Graph
- GIVEN a Graph account of twelve mailboxes
- WHEN a pass runs
- THEN four mailboxes are listed at once, the inbox begun first

#### Scenario: One mailbox failing
- GIVEN a pass over five mailboxes, one of which fails on a dropped connection
- WHEN the pass runs
- THEN the other four are stored, and the pass reports the failure

#### Scenario: One mailbox refused
- GIVEN a pass over five mailboxes, one of which the server refuses to open
- WHEN the pass runs
- THEN the other four are stored, and the pass reports nothing

#### Scenario: Two pages landing together
- GIVEN two mailboxes whose pages arrive at the same moment
- WHEN both are written
- THEN one write lands whole before the other begins

### Requirement: A sent message is in Sent at once
Sending SHALL stage the message as composed into the mailbox the account marks as its sent mail, beside its submission, so Sent shows it before any sync. Gmail and Graph file sent mail themselves: before a page reaches the engine, an arrival carrying the `Message-ID` of a pending create in that mailbox SHALL be named by the create's key, and the create SHALL take the arrival's markers first, so the listing lands the staged copy and nothing is pushed there: the staged copy's `\Seen` is a guess, and Gmail's markers are the message's in every label, so pushing it would mark a message sent to oneself read in the inbox too. Gmail stamps a `Message-ID` of its own on what it sends, and dates it when it sends: the submission SHALL read Gmail's sent copy back for it, and an arrival carrying that one SHALL be named by the create staged under the composed one and reach the engine without its summary, so the create lands whatever date Gmail gave it (the engine lands a create only on an arrival of the same subject, date and sender where the arrival states them). On IMAP the staged copy's push SHALL be the append, made only once the submission went (A message is submitted and a copy is kept). A JMAP account, which sends nothing yet, and an account marking no sent mailbox SHALL stage none. While the submission is in the outbox, a list showing the outbox SHALL list its outbox row alone, not the staged copy; discarding the outbox row SHALL withdraw the copy with it.

#### Scenario: Sent offline
- GIVEN a message sent with no network
- WHEN the Sent mailbox is opened
- THEN the message is there

#### Scenario: A provider filing sent mail itself
- GIVEN a message sent from a Graph account
- WHEN the next sync lists `Sent Items`
- THEN the staged copy is landed on Graph's own copy, and Sent holds one

#### Scenario: A message sent to oneself on Gmail
- GIVEN a message a Gmail account sends to its own address
- WHEN the next sync lists Sent and Gmail delivered the message unread
- THEN it stays unread, in Sent and in the inbox, and the sync marks nothing on Gmail

#### Scenario: Gmail renaming what it sends
- GIVEN a message sent from a Gmail account seconds after it was written, which Gmail sends under a `Message-ID` and a `Date` of its own
- WHEN the next sync lists `SENT`, after the inbox or before it
- THEN the staged copy is landed on Gmail's copy, and Sent holds one

### Requirement: A mailbox can be downloaded whole
A mailbox's row on the mail filter page SHALL offer "Download", which after a confirmation keeps that mailbox whole whatever its account's policy: its scope SHALL be all of its mail, past the account's bound, the fill SHALL widen it below its floor, narrowing the account's bound SHALL NOT collect it, and every listed body SHALL be downloaded. The row SHALL then say it is kept whole and offer "Stop", which returns it to the account's bound and policy, what is stored staying until the bound is narrowed again.

#### Scenario: An archive kept whole
- GIVEN an account bounded to the last year, with bodies on open
- WHEN its Archive is downloaded from the filter page
- THEN every message of the Archive is listed and its body stored, and the account's other mailboxes keep their year and fetch bodies on open

### Requirement: Bodies download behind the list
For each account that is on, the app SHALL raise to `Full`, through the engine's upgrade, every listed message dated on or after its mailbox's frontier in every mailbox but the junk and the trash, every listed message of a mailbox kept whole, and every owed message (Arrivals download whatever their date), after each pass, step and fill step while the app is open: newest first, the mailboxes the mail filter shows before the account's others, the owed ones last, at most 24 bodies an account a step. A step's own messages SHALL be stored from the files it read, never read again. A message with no date SHALL be downloaded only under a frontier of all mail or in a mailbox kept whole, and a pending create never. Whether a message is taken SHALL be read again against the current frontier as its chunk downloads. A body the store already holds under the same link id SHALL be linked rather than fetched where the link id names the message across mailboxes (A link id names a message across mailboxes only where the account lists them as one). The body SHALL be stored as the bytes the server sent, its base moved to it, its summary and sort key kept, its attachment mark restated from its parts. The step SHALL run only while the app is in the foreground, no other sync runs, and on Wi-Fi; it SHALL never be periodic work, and SHALL stop when the user starts a sync or leaves the app. It SHALL start again only on a real trigger (a pass, a step, a fill step, the app returning to the foreground, Wi-Fi coming back), never on a capability change of a Wi-Fi network that stays up. A body that fails SHALL be tried again in the run (A body that fails is tried again in the run). A background run that lists mail SHALL, apart from this step, download the bodies of the messages it is about to notify before posting the notification, so opening it shows them downloaded; a failure there SHALL still notify.

#### Scenario: Within the frontier only
- GIVEN an account whose frontier is 1 September, holding a header from yesterday and one from March
- WHEN the body step runs
- THEN yesterday's body is downloaded and stored, the March one stays a summary

#### Scenario: Junk and trash
- GIVEN a message from yesterday in the junk, its mailbox not kept whole
- WHEN the body step runs
- THEN its body is not downloaded

#### Scenario: A metered network
- GIVEN an account on mobile data
- WHEN a pass would end
- THEN no body is downloaded until Wi-Fi is back

#### Scenario: The same message under two labels
- GIVEN a Gmail message under two labels, its body downloaded in one
- WHEN the body step reaches the other
- THEN the body is linked from the store and not read again

#### Scenario: Wi-Fi staying up
- GIVEN the app open on Wi-Fi, the body step done
- WHEN Wi-Fi reports a new signal strength
- THEN no run starts

### Requirement: The drawer shows bodies left to download
While the body step runs for an account, the account's pill in the drawer SHALL say how many bodies it has left to download, in place of when it last synced, and SHALL go back to that once the step ends.

#### Scenario: A first whole download
- GIVEN an account set to whole mailbox
- WHEN the drawer is opened while its bodies download
- THEN its pill counts the messages left, falling as they land

### Requirement: The mail list shows its background download
While the background fill downloads older mail or bodies and no pass runs, the sync dock SHALL read *Loading older mail* beside a download glyph pulsing gently in opacity, holding still when the system removes animations. While bodies download it SHALL show a bar of the bodies landed out of the run's plan, every account's summed, a body counting once its file is written and a replan adding to the plan; the header fill alone has no bar. The bar SHALL never move back while the fill runs. The dock SHALL show only once a step downloaded something, and SHALL go when the fill ends or pauses (the app left, no Wi-Fi).

#### Scenario: After the first mail sync
- GIVEN a first mail sync that landed the newest messages of an IMAP account
- WHEN the fill widens its mailboxes in the background
- THEN the dock pulses its glyph above the bottom bar, and goes once the fill stops

#### Scenario: Bodies scrolled past
- GIVEN 100 bodies left to download and the list scrolled down
- WHEN 48 have landed
- THEN the dock shows above the bottom bar, its bar near one half

### Requirement: Opening a message waits on no background work
Opening a message SHALL NOT queue behind a step of the background fill or of the body download: its read and its fetch SHALL run apart from them, and what it writes to the store SHALL be written under the store's one writer. A Gmail fetch for the reader SHALL go out ahead of the background requests the account's pacing holds (Gmail is paced below its quota).

#### Scenario: Opening during the fill
- GIVEN the background fill widening a Gmail account
- WHEN a message not on the phone is opened
- THEN its fetch goes out at once, and the reader renders it without waiting for the fill's step to end

### Requirement: The bridge logs to logcat
The Rust bridge SHALL log to logcat under the app's tag, warnings and above only until a debug app turns its debug logs on, then debug and above for its own records, info and above for the libraries under it. Every Gmail request SHALL be logged at debug with its call, its quota units, its pacing wait and the time its answer took, and every widening of a mailbox with its floor and the time it took. A warning the app logs SHALL name an account by its address's domain alone.

#### Scenario: A throttled request
- GIVEN a debug app and a Gmail request answered 429
- WHEN the bridge waits to send it again
- THEN logcat names the status, the reason and the wait

### Requirement: Mail syncs on Wi-Fi only
A mail pass SHALL list nothing, and no step, fill step or body download SHALL run, on a metered network; the outbox SHALL still go out there. The sync dock SHALL then say the sync waits for Wi-Fi (*Waiting for Wi-Fi*), and what was asked SHALL run once an unmetered network is back while the app is open. A background run on a metered network SHALL send the outbox and list nothing. Opening one message SHALL fetch it on any network.

#### Scenario: A first sync on mobile data
- GIVEN an account just connected, on mobile data
- WHEN the mail tab is opened
- THEN nothing is listed, the dock says it waits for Wi-Fi, and the first step runs once Wi-Fi is back

#### Scenario: Opening a message on mobile data
- GIVEN a message not on the phone, on mobile data
- WHEN it is opened
- THEN it is fetched and shown

### Requirement: An account's mail comes in steps
An account's mail SHALL come in steps: a step SHALL bring about 50 messages whole (headers and body, plain `Full`), older than what it holds, never counted by an offset, on the account's one session, its reads in small batches one after another. Each backend SHALL decide how a step finds them and batches them. The first sync SHALL be one step of the account over the mailboxes the filter ticks: the inbox alone on an account other than Gmail, every label but Trash and Spam on Gmail. After it, a Gmail account SHALL step as a whole (All Mail), and any other account mailbox by mailbox. A step SHALL leave out the junk and the trash. A view filtered to one mailbox of an account that has several SHALL step that mailbox alone. A step finding nothing older SHALL leave the account at all mail, or the one mailbox it stepped alone.

#### Scenario: A first sync
- GIVEN an account just connected, on Wi-Fi
- WHEN the mail tab's first sync runs
- THEN about 50 messages of its inbox are listed and readable offline when it ends, and no other mailbox is listed

#### Scenario: A small account
- GIVEN an account holding 30 messages
- WHEN its first step runs
- THEN all 30 are on the phone, and the list has nothing more to load

### Requirement: A mail step counts the bodies it brings
A mail step SHALL fill its account's part of the dock's bar with the bodies it brought out of the bodies it planned: about 50 for a step the bridge walks (Gmail, Graph, JMAP), what it brought once the walk answers; for IMAP, the bodies its listing left to read, known once its mailboxes are listed. A body SHALL count once its file is written, as the backend writes it (Gmail by batch of 10, Graph by `$batch`, IMAP as each streamed body starts, JMAP one blob at a time). The bar SHALL run indeterminate while the first account lists. A pass of steps over several accounts SHALL weigh each account alike.

#### Scenario: Load more on Gmail
- GIVEN a Gmail account with older mail
- WHEN *Load more* is tapped
- THEN the bar runs indeterminate while the step lists, then fills ten bodies at a time, and is full once the 50th is written

#### Scenario: Two accounts
- GIVEN accounts A and B shown together, both with older mail
- WHEN *Load more* is tapped and A's step ends
- THEN the bar stands at one half, and B's bodies carry it on

### Requirement: An account's frontier is where its steps reached
Each mail account SHALL keep a frontier, as app state beside the account: the `Date` of the oldest message its steps brought, leaving out a message dated more than a day before it was received (an import, a wrong clock), which is held and shown once the list's floor passes it; the oldest of them when every one is such. A step walking by reception (Gmail, JMAP without `sentAt`) SHALL never leave a frontier older than the oldest reception it brought, since a message it left out was received before that and may be dated after its oldest `Date`. A step over one mailbox alone SHALL move that mailbox's own frontier and never the account's. On Gmail a mailbox's frontier SHALL be the older of its own and its account's; on any other account, whose mailboxes step one by one, its own once it holds one, else its account's, and a mailbox with a frontier of its own SHALL have more to load while that one is not all mail. A step SHALL only move a frontier back; only the account's settings move it later (A window moved later frees the bodies below it), a mailbox's own frontier older than the account's new one then going. The merged list's floor SHALL be the most recent of the shown mailboxes' frontiers and of their coverage floors, a Gmail or JMAP mailbox bringing no coverage floor.

#### Scenario: An imported message
- GIVEN a step bringing messages dated from 8 to 9 October and one dated March 2019 received on 9 October
- WHEN it ends
- THEN the frontier is 8 October, the March 2019 message held and not listed above it

#### Scenario: A late delivery on a step by reception
- GIVEN a Gmail step bringing messages received from 14:00 to 18:00, one of them dated 09:00 and received at 15:00
- WHEN it ends
- THEN the frontier is 14:00, so no message received before 14:00 but dated after 09:00 is missing above it, and the 09:00 one is held and shown once the frontier passes it

#### Scenario: A step over one label
- GIVEN a Gmail account whose frontier is 1 October, its view filtered to the label Clients
- WHEN *Load more* brings Clients down to 1 September
- THEN Clients lists down to 1 September, and the merged view still ends at 1 October

#### Scenario: Sent ticked later
- GIVEN a Microsoft account whose inbox reached 1 August, its Sent ticked today and first listed down to 1 October
- WHEN *Load more* is tapped
- THEN Sent steps from 1 October, not from 1 August

### Requirement: The mail list ends on Load more
While a shown account that is on has more to load, the mail list SHALL end on a footer: a button, *Load more*, over a line saying about how many messages a step brings each account, or each mailbox where one steps mailbox by mailbox (*About 50 more per account*, *About 50 more per mailbox*). A Gmail account shown by one of its labels alone has more to load while that label's frontier is not all mail; any other account has more in each shown mailbox whose frontier is not all mail. A tap SHALL take one step of each such Gmail account and of each such mailbox of any other account, one after another under the sync dock, then read the list again and download the bodies left. While a step or any other pass holds the sync (a tap's, the first sync's, a pull's, the drawer's, a background run's), the button SHALL be disabled and read *Loading more*, so a second tap queues nothing, and SHALL read *Load more* again once every account's step ended. Off Wi-Fi the line SHALL add that it waits for Wi-Fi and the button SHALL be disabled. Mailboxes kept whole SHALL take no part. The junk and the trash, which no step of their account brings, SHALL take part only when their account shows one of them alone: a tap SHALL then step it by its label on Gmail (`labelIds` `SPAM` or `TRASH` with `includeSpamTrash`), and elsewhere widen it by its next chunk of headers, its bodies left to opening, until it is listed down to its account's bound. The footer SHALL hide under a search, and SHALL stand in for an empty list's empty state.

#### Scenario: Two accounts
- GIVEN accounts A and B shown together, both with older mail
- WHEN *Load more* is tapped
- THEN the button reads *Loading more* and is disabled while A then B take a step, and the list reaches down to the more recent of their new frontiers

#### Scenario: Gmail's spam
- GIVEN a Gmail account whose spam was never listed, shown alone
- WHEN *Load more* is tapped
- THEN about 50 of its newest spam messages are brought

#### Scenario: During the first sync
- GIVEN an account's first sync running
- WHEN the list's end is reached
- THEN the footer reads *Loading more*, disabled

#### Scenario: Off Wi-Fi
- GIVEN a list on mobile data
- WHEN its end is reached
- THEN the footer says it waits for Wi-Fi, and its button does nothing

#### Scenario: Two mailboxes of one Microsoft account
- GIVEN a Microsoft account whose inbox and Sent are ticked, both with older mail
- WHEN *Load more* is tapped
- THEN its inbox then its Sent take a step, about 50 each

### Requirement: A Gmail account keeps its step's messages under the hood
A Gmail account SHALL hold a hidden collection standing for its account-wide step, Gmail's All Mail, every message a step brings landing in it beside the mailboxes its labels name, a message filed under no mailbox label (archived) landing in it alone, with no body. It SHALL be among the mailboxes a step asks the store whether it holds a message in, so no step reads a message twice, and SHALL NOT be listed: not on the filter page, not under a chip, not in a list or a search. A step over the trash or the junk alone SHALL ask over that mailbox alone, what lies there having been taken out of every other.

#### Scenario: An archived message
- GIVEN a Gmail message filed under no mailbox label
- WHEN a step brings it
- THEN it is stored, no mailbox shows it, and the next step does not read it again

### Requirement: A Gmail step is a set difference
A Gmail step SHALL walk the account's `messages.list` (no `labelIds`, `includeSpamTrash=false`, 500 ids a page) from the top, newest received first, keeping the ids the store does not hold anywhere in the account until it holds about 50, and SHALL never filter on a date (`before:` on `internalDate` or `Date`). A view filtered to one label SHALL walk that label's listing (`labelIds`). The account's `historyId` SHALL be taken before the walk. The ids kept SHALL be read with `format=minimal` for their sizes, then with `format=raw` in batches of at most 10 messages and about 8 MB, one batch at a time, a message over about 5 MB read alone. Each message SHALL be read once and placed in every mailbox its `labelIds` name, a message in the trash or the spam in that one alone, its body filed once and linked into the others. The first step SHALL open every label's mailbox it fills as a round closed on that `historyId`, so the next pass is a history replay; a later one SHALL add to them. It SHALL NOT open the junk or the trash, which no step fills: their first pass, once shown, SHALL be a round over the label, listing what they already hold.

#### Scenario: Two labels
- GIVEN a Gmail message filed under INBOX and Clients, not on the phone
- WHEN a step brings it
- THEN it is read once, and both mailboxes hold it whole

#### Scenario: A gap
- GIVEN a Gmail account holding its 50 newest messages but one a failure left out
- WHEN the next step runs
- THEN the missing one is among the messages it brings

### Requirement: Bodies cross the bridge as files
A message read whole for the store SHALL cross the bridge as a file: `fetchMessageSources(handle, collection, ids, dir)` SHALL write one file per message into `dir` and answer each one's id, path and size (with its labels and reception on Gmail), a message gone or not handed over left out, an expired token failing the call. It SHALL dispatch per backend, a backend without batches of its own reading one message after another. JMAP SHALL read the `blobId`s of every id in one `Email/get` (chunked by `maxObjectsInGet`) and download the blobs one after another, never one `Email/get` per message. On IMAP it SHALL read the sizes (`UID FETCH <set> (UID RFC822.SIZE)`), then one streamed `UID FETCH <set> (UID BODY.PEEK[])` per batch of at most 50 messages and about 12 MB, a message past it alone, each body written to its file as it arrives; a batch the server refuses SHALL be read one message after another. The bridge SHALL describe the file in one read (`describeMessage`: its content hash, its summary, its attachments), and the file SHALL be moved into the blob store under that hash, never read on the Java side nor copied, and handed to the engine as a body already persisted. Opening one message SHALL go the same way, and an attachment SHALL be written from the stored file to its own file.

#### Scenario: A batch of bodies
- GIVEN ten Gmail messages to download
- WHEN the body step reads them
- THEN one batch request answers them, each written to its own file, and no body crosses as a string

#### Scenario: An IMAP batch
- GIVEN 40 IMAP messages of an inbox to download
- WHEN the body step reads them
- THEN one `UID FETCH` of their sizes and one streamed `UID FETCH` of their bodies answer them, each written to its own file

#### Scenario: JMAP bodies
- GIVEN ten JMAP messages to download
- WHEN the body step reads them
- THEN one `Email/get` names their blobs, and each blob is downloaded into its own file

#### Scenario: Opening a message not on the phone
- GIVEN a message the store holds at meta
- WHEN it is opened
- THEN it is read into a file, moved into the blob store under the hash the bridge computed, and parsed from there

### Requirement: Arrivals download whatever their date
A message a delta lists new to the store (IMAP CONDSTORE or QRESYNC, Gmail history, Graph delta, JMAP changes), and a message a step brought whose body did not land, SHALL be owed: its body SHALL download on Wi-Fi whatever its `Date`, a delayed message or one filed from older mail included, its row not saying *Not downloaded* meanwhile. What is owed SHALL be kept beside the account and survive a restart; one in a mailbox that downloads nothing (junk, trash) SHALL be dropped.

#### Scenario: A delayed message
- GIVEN an account whose frontier is 1 October
- WHEN a pass lists a new message dated 20 September
- THEN its body downloads with the others

#### Scenario: Across a restart
- GIVEN an arrival dated below the frontier, its body not downloaded when the app was closed
- WHEN the app is opened again on Wi-Fi
- THEN its body downloads

### Requirement: A dead connection is dropped, never read again
The transport SHALL drop an origin's connection on any read or write failure, a read timeout included, and at the end of its stream, and the bridge SHALL tell it to on any transport error, on every backend. Before a new HTTP request on a held connection, the connection SHALL be dropped unless the last answer on it was read to its end by its framing (`Content-Length` or chunked) and did not say `Connection: close`, so no answer, late or cut short, is ever read as another request's. A stream a run left out of step, stopped before its reply came, SHALL have its connection dropped before its origin is opened again, whatever the protocol. A chunk size that is not bare hex digits, or names more than 64 MiB, SHALL count as framing that cannot be told: the answer passes through untouched and its connection is not reused. A reused connection that ends or fails before the first byte of an answer to an idempotent request (GET, HEAD, OPTIONS, PROPFIND, REPORT, PUT, DELETE) SHALL be reopened and the request sent again once (RFC 9112 section 9.3.1); a read that timed out SHALL NOT, the server being perhaps still at work on it, and any other request SHALL fail. A verb on a held session that fails after its connection was lost SHALL be run once more on a reopened session, an IMAP one greeted and authenticated again; a verb a live server refuses SHALL NOT be run again. An IMAP session whose command an internal failure cut off (a panic caught at the native call) SHALL open its connection again, greeted and authenticated, before its next verb, its read buffers built anew. A session spanning native calls SHALL keep its read buffers and lend them to each call's catalogue (io-free's `App::with_buffers`), never moving them, so the out-of-step mark io-free sets on a command cut off stays with the session, where its next verb reads it.

#### Scenario: Graph after two idle minutes
- GIVEN a Graph session idle for two minutes, its connection closed by the server
- WHEN the body step reads the next message
- THEN the read goes out again on a new connection, and the body is stored

#### Scenario: An answer that came too late
- GIVEN a read that timed out before its answer arrived
- WHEN the next request goes out
- THEN it goes on a new connection, and the late answer is never read as its own

#### Scenario: A run stopped before its reply
- GIVEN a run that wrote a request and stopped before reading its reply
- WHEN the next run opens the same origin and sends its own request
- THEN it goes on a new connection, and the late reply is never read as its own

#### Scenario: An IMAP command cut off by a panic
- GIVEN an IMAP session whose LIST panicked after it was sent, its answer unread
- WHEN the next verb runs on the session
- THEN the connection opens again, signed in, and the verb reads its own answer

#### Scenario: A slow PUT
- GIVEN a CalDAV PUT whose answer takes longer than the read timeout
- WHEN the read times out
- THEN the PUT fails and is not sent again

#### Scenario: A dead IMAP connection
- GIVEN an IMAP session whose socket the server closed
- WHEN the next verb runs on it
- THEN the session is opened again and the verb answers

### Requirement: A body that fails is tried again in the run
A body the server does not hand over SHALL be put back at the end of its account's plan and tried again later in the same run, on a reopened session, at most 3 times a run. A message whose body failed every attempt SHALL say so in its row (*Download failed*), and no run SHALL plan it again until its mailbox is listed anew or the app starts again, so a run never starts for it alone. A download failing as a whole SHALL put its messages back the same way, an expired token renewed when the session reopens; an account whose download fails as a whole twice in a row SHALL leave the run.

#### Scenario: One body refused once
- GIVEN a body step whose server fails one message's read once
- WHEN the run goes on
- THEN that message is read again after the others and stored

#### Scenario: A body refused every time
- GIVEN a body step whose server fails one message's read every time
- WHEN its 3 attempts are spent and the step is started again before any listing
- THEN nothing is planned and nothing is asked of the server, until its mailbox is listed again

#### Scenario: A token expiring mid-run
- GIVEN an account whose token expires while its bodies download
- WHEN the next chunk is read
- THEN the token is renewed and the run goes on

### Requirement: A body gone is given up until a new listing
A message the server answers gone when its body is asked for (a 404 on Gmail or Graph, a UID with no size on IMAP, no email for its id on JMAP) SHALL be told apart from a body not handed over: the bridge SHALL name it, it SHALL NOT count as a failed attempt, it SHALL be owed no more, and no run SHALL plan it until its mailbox is listed anew, the next listing taking it away. Its row SHALL say *Not downloaded*.

#### Scenario: A message deleted for good after the listing
- GIVEN an owed Gmail message deleted for good after the history replay that listed it
- WHEN the body step asks for it
- THEN it is asked once, owed no more, and no later run asks for it until its mailbox is listed again

### Requirement: An IMAP step widens from the account floor
An IMAP account's first step SHALL read the 50 newest `Date`s of each mailbox it brings bodies to (A mailbox is listed a chunk at a time), take the 50th newest of them all as its floor, list every ticked mailbox from that floor (the inbox alone on an account listed for the first time, the filter page's default), the junk and the trash included when ticked, so each next pass is a delta, leave that floor as the frontier (all mail when those mailboxes hold 50 or fewer in all), then read whole every message it listed from that floor but the junk's and the trash's: about 50 bodies whatever the mailboxes. A later step SHALL widen the mailbox holding the most recent coverage floor by 50 until about 50 stored messages lie between it and the frontier, move the frontier to the `Date` of the 50th of them by `Date`, ties included, then read whole the messages between the new frontier and the old, one mailbox after another.

#### Scenario: A first IMAP step
- GIVEN an IMAP account whose inbox holds 3,000 messages, one an hour, and whose sent mail holds one every three hours, both ticked
- WHEN its first step runs
- THEN the account's 50 newest by `Date`, about 37 of the inbox and 13 sent, are on the phone whole, and every ticked mailbox is opened for the next pass's delta

#### Scenario: Load more on IMAP
- GIVEN an IMAP account after its first step
- WHEN *Load more* is tapped
- THEN about 50 older messages are listed and read whole, the frontier moved to the oldest of them

### Requirement: An IMAP search is kept while its mailbox stands
The UIDs a `UID SEARCH` or `UID SORT` found SHALL be kept per mailbox, UIDVALIDITY and scope for the session, and the header fields a floor read reused by the round after it, until the mailbox's EXAMINE reports another UIDNEXT, HIGHESTMODSEQ or message count; header fields SHALL be kept only on a server reporting a HIGHESTMODSEQ, and a write SHALL drop what was kept.

#### Scenario: A round after a floor
- GIVEN a CONDSTORE server whose inbox floor was just read, no message arriving meanwhile
- WHEN the inbox is listed from that floor
- THEN no header field is read twice, and a page after the first searches no more

### Requirement: A JMAP step is one anchored query
A JMAP step SHALL be one `Email/query` over the account with `inMailboxOtherThan` the trash, the junk and every mailbox the account's step does not take (`inMailbox` for a step over one mailbox), sorted by `sentAt` descending when the account's mail capability lists it in `emailQuerySortOptions`, else by `receivedAt`, with `calculateTotal` and `collapseThreads` false and a limit of about 50, its `Email/get` back-referenced for the summary properties, `receivedAt` and `blobId`. The account's `Email` state SHALL be read before it, as the checkpoint. A step SHALL answer the ids its query reached last, oldest first, and the next step SHALL query from the first of them with `anchorOffset` 1; a query refused with `anchorNotFound` SHALL be asked again from the next one, and once none is left SHALL page by `receivedAt` below the frontier, two days of margin above it. Each `Email` the store does not hold SHALL be downloaded by its blob, one after another on the account's session, and placed in every mailbox its `mailboxIds` names; one the store holds SHALL be passed over, a window held whole moving on to the next, a few queries at most. A body that fails SHALL leave the anchors before it, so the next step reads it again. The app SHALL keep the anchors beside the account's frontier, per account and per mailbox stepped alone, and SHALL save them only once the step landed. A JMAP account SHALL be listed account-wide, as a Gmail one is.

#### Scenario: A second step
- GIVEN a JMAP account whose first step brought its 50 newest inbox messages
- WHEN *Load more* is tapped
- THEN one query over the inbox, anchored on the oldest of them, answers the next 50, read whole

#### Scenario: The anchor deleted
- GIVEN the oldest message of the last step deleted on the server since
- WHEN the next step runs
- THEN its query is asked again from the message before it, and no message is skipped

#### Scenario: Two mailboxes
- GIVEN a JMAP message filed in the inbox and in Clients, not on the phone
- WHEN a step brings it
- THEN it is downloaded once, and both mailboxes hold it whole

### Requirement: A JMAP delta is read once per pass
The mailboxes of a JMAP pass SHALL share one replay of `Email/changes` from a given state, its touched messages read once with the summary properties, each mailbox taking as members those whose `mailboxIds` name it and as gone the others and the destroyed ones. A state the server can no longer compute changes from SHALL be refused for the engine to open a round, as before.

#### Scenario: A pass over five mailboxes
- GIVEN a JMAP account of five mailboxes, one message moved since the last pass
- WHEN a pass runs
- THEN `Email/changes` is asked once, the message is read once, and it leaves one mailbox for the other

### Requirement: A Graph step lists the account by date
A Graph step SHALL list the account's messages (`/me/messages`) newest `Date` first (`$orderby=sentDateTime desc`), selecting the id, `sentDateTime`, `receivedDateTime`, `parentFolderId` and the MAPI size, filtered `sentDateTime le F` on the frontier (a view filtered to one folder: that folder's own) and from the account's bound, about 50 a request and some slack, keeping messages until it holds 50 and every one sharing the 50th one's `Date`. It SHALL leave out the messages the store holds dated `F` (the step before brought them), and those in the trash, the junk, a mailbox kept whole or a folder outside the roster. A request answering fewer than it asked for SHALL end the step with nothing older left; otherwise the next request SHALL list from the oldest `Date` reached, that second included and the ids already seen left out, never through `nextLink`, and below it once a whole page of that second was seen. An answer naming `InefficientFilter`, or a 504, SHALL list each folder the same way and merge them by `Date`. A view filtered to one folder SHALL list that folder alone. Every folder stepped SHALL then be listed by band down to the oldest `Date` the step brought, the folders holding its messages first, and the step's bodies stored from what it read.

#### Scenario: Three folders
- GIVEN a Graph account whose 50 newest messages lie in Inbox, Sent Items and Projets, and older ones in the trash
- WHEN a step runs
- THEN one listing names the 50, the trash's left out, and each of the three folders is listed by band down to the oldest of them

#### Scenario: A busy second
- GIVEN a Graph account whose 50th newest message shares its `Date` with four older ones
- WHEN a step runs
- THEN it brings 54, and the next step starts below them

### Requirement: Graph bodies come twenty to a batch
A Graph account SHALL read bodies through `$batch` calls of up to 20 `$value` GETs and about 4 MB of declared size, one call at a time on the account's session, a message over 1 MB, or whose size Graph does not state, read alone with a plain GET, as SHALL be one whose batched answer is not a base64 body. An item throttled inside a call (429) SHALL wait the `Retry-After` its own answer names, once, then go in the next call; an item failing again, or failing otherwise, SHALL be left out of the answer, and one gone (404) too. `fetchMessageSources` on Graph SHALL read the sizes first, 20 ids to a `$batch`.

#### Scenario: Fifty bodies
- GIVEN fifty messages of about 40 KB, one of 3 MB
- WHEN a step reads them
- THEN three batch calls read 49 of them and one GET the large one

#### Scenario: A throttled item
- GIVEN a batch answering one item 429 with `Retry-After: 2`
- WHEN the read goes on
- THEN it waits 2 s and reads that item again in the next call

### Requirement: A link id names a message across mailboxes only where the account lists them as one
A message's link id SHALL be its handle. Only on an account listed account-wide (Gmail, JMAP), whose id names one message across its mailboxes, SHALL a body be linked from another mailbox under the same link id, and only from the same account (pimdir STORAGE §14). On IMAP a link id is a UID, naming a message in its own mailbox alone, and on Graph a folder's copy alone: no body SHALL be linked there, every body being fetched. Once per such account, every body its mailboxes hold under a link id another collection holds with the same body SHALL be released back to its summary, both sides, unless the message still needs it (a conflict, a pending create, a local edit), so the body step reads it again.

A pending create's origin, the binding its push copies from (pimdir SYNC §3), SHALL be one of the same account, as the roster records it, and kind holding the body the create carries, when it carries one, and, for mail, the create's `Message-ID`, a holder whose removal is staged counting and a live one taken first (origin_for_link): an IMAP copy SHALL come from the mailbox holding that message, whatever other mailbox reuses its UID.

#### Scenario: Two IMAP mailboxes holding the same UIDs
- GIVEN an IMAP account whose inbox and archive both hold UIDs 1 to 120
- WHEN a step reads the bodies of UID 120 in both
- THEN each holds its own message's body, both read from the server

#### Scenario: A store upgraded over wrongly linked bodies
- GIVEN an IMAP account whose sent UID 120 holds the inbox UID 120's body
- WHEN its next pass lists its mailboxes
- THEN both bodies are released, and the body step reads each message's own

#### Scenario: A copy from a mailbox whose UID another reuses
- GIVEN an IMAP account whose inbox and archive both hold a UID 42, two different messages
- WHEN the archive's 42 is copied into Sent
- THEN the sync copies the archive's 42, not the inbox's

### Requirement: No message or calendar object can overflow the bridge's stack
The bridge SHALL walk a message's MIME tree with a stack of its own, at most 64 levels, parts nested deeper left unnumbered, and SHALL derive a message nesting deeper than that from its header alone. It SHALL refuse a calendar object whose components nest deeper than 16 levels, a folded `BEGIN` counted. Every one of these SHALL hold on a 1 MiB thread, the stack of an ordinary Java thread.

#### Scenario: Ten thousand nested parts
- GIVEN a message nesting 10 000 `multipart/mixed` parts
- WHEN a body pass stores it and the reader opens it
- THEN it is stored and read, its subject shown, and the app keeps running

### Requirement: A body whose reading kills the app is given up
A read of a body SHALL be marked on disk before it starts and cleared once it ends. A body whose read the process did not survive 3 times SHALL never be fetched or read again: its row SHALL say *Download failed*, it SHALL be owed no more, and opening it SHALL say it could not be read.

#### Scenario: A body that crashes the app
- GIVEN a body whose reading kills the app on every attempt
- WHEN three runs try it
- THEN the fourth run skips it, its row says *Download failed*, and the app no longer dies

### Requirement: A link in a message opens only when tapped
The reader SHALL open a link only when the reader tapped it in the message itself (a gesture, in the main frame), only for `http`, `https` and `mailto`, as a browsable intent with no component, and SHALL not log it. A meta refresh, a frame or any other scheme SHALL open nothing.

#### Scenario: A meta refresh to a tracker
- GIVEN a message carrying `<meta http-equiv="refresh" content="0;url=https://tracker.example/">`
- WHEN it is opened
- THEN no browser opens

### Requirement: A failed native call answers an error
A native call that panics or meets a JNI failure SHALL answer `{"error": "Internal error: .."}`, its panic message cut to 160 characters, never a null string; one answering a primitive SHALL log and answer its default; no native entry point SHALL let a panic unwind into the JVM.

#### Scenario: A panic in the bridge
- GIVEN a bridge call that panics
- WHEN the Java side reads its answer
- THEN it throws a PimalayaException naming an internal error

### Requirement: A killed run leaves nothing in the cache
On every start, the app SHALL remove the folders a body download writes into and the copies an import stages that are older than an hour. An attachment's file name SHALL drop control and format characters and take at most 200 bytes in UTF-8, cut between characters, its extension kept.

#### Scenario: A body download killed midway
- GIVEN a body download killed with messages in its cache folder
- WHEN the app starts more than an hour later
- THEN the folder is gone

### Requirement: A send that may have gone waits for the user
A submission that fails after the whole message was handed over and before any verdict came back SHALL be uncertain: over SMTP once the data's final `.` was written, over JMAP, Graph or Gmail once the submission's own request was written whole and no verdict was read back: no answer, an answer cut short after its status line, a 2xx whose body does not parse; or when a 500, 502, 503 or 504 answered. It is told by the failure, never by its status alone: only a request that could not be built (an unparsable URL, a body that does not serialize, an argument refused before sending) or was never written whole, and on JMAP any failure before the `EmailSubmission/set` (the identities, the mailboxes, the upload, the import into Drafts), SHALL leave the message pending. A Gmail 403 naming no rate keeps parking the message as refused, the user sending it again (owner decision 2026-11-18). An uncertain submission SHALL park its row by `unconfirm_action`, the statement alone writing the reserved prefix `unconfirmed: ` its error begins with (pimdir STORAGE §15.2), shown as *May have been sent*, and SHALL never be handed over again on its own. The reader SHALL offer *Send again* on it, which puts the same row back among the pending ones (`retry_action`, STORAGE §15.5), its id and its attempts kept, in its place in the queue's order.

#### Scenario: The connection dies after the final dot
- GIVEN an SMTP server that closes the connection after the message's final `.`
- WHEN the sync drains the queue
- THEN the row is parked, reads *May have been sent*, and the next sync hands nothing over

#### Scenario: A 200 that does not parse
- GIVEN Gmail answers a send 200 with a body that is not JSON
- WHEN the drain ends
- THEN the message is parked as *May have been sent* and the next drain does not send it

#### Scenario: A 202 cut short
- GIVEN Graph answers `sendMail` 202 and the connection drops before the answer's end
- WHEN the drain ends
- THEN the message is parked as *May have been sent*

#### Scenario: The app stops while sending
- GIVEN a message the drain is handing over
- WHEN the app is killed before the server's answer is recorded
- THEN the next sync parks it as *May have been sent* and sends the messages behind it

#### Scenario: The user sends it again
- GIVEN a message parked as *May have been sent* that the recipient never got
- WHEN the user opens it and taps *Send again*
- THEN its row is pending again, before a message queued after it, and the next sync hands it over

### Requirement: A copy or append is not made twice
Where the server has no MOVE, a relocation SHALL search the target for the message's `Message-ID` (`UID SEARCH HEADER`) before its COPY and skip the COPY when it is there, so a relocation run again after a lost answer disposes of the original without filing a second copy. A copy SHALL be skipped the same way when its target holds the message: on IMAP by `UID SEARCH HEADER`, on Graph by the target folder's messages filtered on the source's `internetMessageId`. An `APPEND` of a message whose `Message-ID` the mailbox already holds SHALL be skipped and count as done. A message carrying no `Message-ID` SHALL be copied and appended as before.

#### Scenario: A COPY whose answer was lost
- GIVEN a server without MOVE whose connection dies after a COPY into Archive and before its answer
- WHEN the relocation runs again on a new session
- THEN Archive holds one copy and the original is disposed of

### Requirement: A step asks the store which of a page it holds
A mail step SHALL NOT carry the handles the store holds: each backend SHALL ask the store which of a page it lists the store holds, a page at a time, through the driver it was handed. Whether a mailbox holds anything SHALL be one indexed probe.

#### Scenario: A Gmail step over a large account
- GIVEN a Gmail account of 500k stored messages
- WHEN Load more runs a step
- THEN each listed page of 500 ids is asked of the store, and no list of 500k handles crosses the bridge

### Requirement: A step and a pass skip a mailbox the server refuses to open
The bridge SHALL answer a `NO` to an IMAP `EXAMINE` or `SELECT` (RFC 3501 6.3.1, 6.3.2: a mailbox that does not exist or cannot be accessed, whatever its text and whether it carries RFC 5530's `[NONEXISTENT]`) with status 404, as it answers a Graph folder or a Gmail label gone, and SHALL NOT answer a `BAD`, a `BYE`, a closed connection or a refused sign-in so. A mail step SHALL leave such a mailbox out: of an IMAP first step's account floor and listing, of a later step's widening, and of a first step's listings elsewhere, the others stepped as if it were not there, and a step that left one out SHALL NOT report the account held whole. A pass SHALL skip such a mailbox and report nothing for it. When every mailbox a step reads, or every mailbox of a pass, is refused, the first refusal SHALL be reported. The next pass's roster SHALL drop a mailbox the server no longer lists, with its messages, unless it holds a body the server has not got (a message not pushed, the target of a staged move included, or an edit): it SHALL stay until that body has left, as an address book or a calendar does, since dropped with it, the move's source would push a plain delete. Forgetting an account drops them all.

#### Scenario: A folder deleted between the roster and the step
- GIVEN an IMAP account whose roster names a folder another client deleted since, and Exchange answering its `EXAMINE` `NO ... doesn't exist.`
- WHEN its first step runs
- THEN the account floor is taken across its other mailboxes, they are listed and their bodies read, and the step succeeds

#### Scenario: A label a new session does not see yet
- GIVEN a Gmail IMAP account whose label made seconds ago a fresh session refuses, `NO Unknown Mailbox`
- WHEN *Load more* runs a step
- THEN the other mailboxes widen, and the label is stepped by a later step once the server shows it

#### Scenario: A server refusing everything
- GIVEN an Exchange account whose backend is away, every `EXAMINE` answered `NO`
- WHEN a step runs
- THEN the step fails with the refusal, and no frontier moves

### Requirement: A push converges on a message gone
A write on one message that the server answers 404 (a message deleted for good, purged from the trash or the spam, or a Gmail draft saved under a new id since the listing) SHALL be taken as converged: a removal, a move and a marker accepted, a move's target create withdrawn, and a copy of it refused. The bridge SHALL answer such a write as done on Gmail and Graph, and a JMAP `notFound` likewise, a copy keeping its 404. A push SHALL NOT fail a pass with a 404, so only a mailbox's own reads are taken as the server refusing it.

#### Scenario: A message purged between the listing and the push
- GIVEN a deleted message staged for removal, purged from the trash on the server after the pass listed it
- WHEN the pass pushes the removal
- THEN it is accepted, and the page the pass listed lands

#### Scenario: A copy of a message gone
- GIVEN a copy staged of a message the server no longer holds
- WHEN it is pushed
- THEN it is refused

### Requirement: A rich message is written in Markdown
The composer SHALL show a rich message styled, with no Markdown syntax on screen, its toolbar setting and taking off styles, lists and quotes; the message SHALL be read in from Markdown and written out as Markdown. Typed syntax SHALL stay text, escaped in the Markdown. Sending SHALL produce `multipart/alternative` with the Markdown as the text/plain part and an HTML part limited to paragraphs, strong, emphasis, strikethrough, inline code, links, lists, list items, quotes and line breaks. HTML written in the Markdown SHALL be escaped, never sent as HTML.

#### Scenario: A bold word and a link
- GIVEN a message reading `See **this** [page](https://example.org)`
- WHEN it is sent
- THEN its plain part reads the same, and its HTML part carries `<strong>this</strong>` and `<a href="https://example.org">page</a>`

#### Scenario: Typed HTML
- GIVEN a message containing `<img src="https://tracker.example/x.gif">`
- WHEN it is sent
- THEN the HTML part shows that text escaped and loads nothing

### Requirement: A reply quotes the original as Markdown
A reply SHALL convert the original to Markdown when the composer opens and quote every line with `> `; an HTML original SHALL keep its emphasis, links, lists and quotes, its own HTML never sent again.

#### Scenario: Replying to an HTML message
- GIVEN an HTML message with a bold word and a bulleted list
- WHEN it is replied to
- THEN the composer opens rich, with the original under `> ` as Markdown keeping the bold word and the list

### Requirement: The format is chosen per message
A new message SHALL start in the account's default format; a reply SHALL start rich when the original has an HTML part and plain otherwise.

#### Scenario: Replying to a plain-text message
- GIVEN a message with a text/plain body only
- WHEN it is replied to
- THEN the composer opens in plain text

### Requirement: The composer sends and waits for a reply
A long press on Send SHALL offer Send and Send and wait for a reply; the latter SHALL queue the mail as Send does and file a task carrying `CATEGORIES:waiting` in the calendar the last capture went to, its first recipient as `CONTACT` and the `Message-ID` it was queued under as an `ATTACH` `mid:` URI.

#### Scenario: Waiting on a recipient
- GIVEN a mail to Léa Martin
- WHEN it is sent with Send and wait for a reply
- THEN Waiting For holds its subject, waiting on Léa Martin, linked to the sent mail

### Requirement: The mail search reads the index
The mail list's search SHALL read its words as a query of pimdir SEARCH §8 at search-v1 (search-v1.0.0), answered by the index over every field of every stored message, the body's text included. It is ordered newest first or by title (io-pimdir's `NewestFirst` and `Title`; no oldest-first, sender or relevance order), with the sender and subject match it had before kept beside the index's hits. `mid:` SHALL match a stored `Message-ID` whole, with or without its angle brackets. `label:` and `property:` SHALL read the store's item properties, which the app writes none of. A query the language refuses, a reserved form (`~`, `/`, `{`) among them, SHALL say why on the search field, the sender and subject match still answering.

#### Scenario: A word of a body
- GIVEN a stored message whose body alone holds `roadmap`
- WHEN the user searches `roadmap`
- THEN the message is listed

#### Scenario: A refused query
- GIVEN a message whose subject is `Re: weekly`
- WHEN the user searches `re: weekly`
- THEN the search field says the field `re` is not one of the language's, and the message is listed by its subject

### Requirement: An IMAP listing that skipped a response is not whole
io-imap skips an untagged response it cannot decode and hands it back beside the result. The bridge SHALL NOT take such an answer for a whole listing where what it lacks would read as gone: a `LIST` (the roster drops a mailbox it lacks), a `UID SEARCH` or a `UID SORT` (a round's members, its enumeration, a floor, a copy already filed), an `EXAMINE` stating no `EXISTS` (read as an empty mailbox) and a `UID FETCH` lacking a UID it asked for (read as a message gone, by a round's page as by a body read) SHALL fail with an error naming the command and how many responses went unread, so the roster, the page, the floor or the read fails and nothing is dropped. A FETCH response io-imap decodes in part (io-imap 0.11) SHALL count as a response unread, the message it read in part left out of the answer, as io-imap 0.9 skipped the whole line: a message lacking an item asked (its flags, its header, its size) would read as one stating none. A `UID FETCH` answering every UID asked SHALL stand, whatever else was skipped. A QRESYNC `SELECT` that skipped a response SHALL hand what it read with the checkpoint it was asked from, so the next delta asks again for what the response held. An `ALERT` response code SHALL be logged as a warning.

#### Scenario: A mailbox line that does not decode
- GIVEN a `LIST` answering two mailboxes and a line no client decodes
- WHEN the roster is read
- THEN it fails, and no mailbox is dropped for being absent from it

#### Scenario: A message line that does not decode
- GIVEN a round's page asking UIDs 1 to 3, the server answering UID 2 with flags no client decodes
- WHEN the page is read
- THEN it fails, and UID 2 is not read as gone

#### Scenario: A line that is none of the page's
- GIVEN a `UID FETCH` answering every UID asked, beside a line that does not decode
- WHEN the page is read
- THEN it lists every UID asked

#### Scenario: A delta that skipped a line
- GIVEN a QRESYNC `SELECT` from `7:9` answering a `VANISHED`, a changed message, `HIGHESTMODSEQ 12` and a line that does not decode
- WHEN the delta is read
- THEN the gone and the changed are handed, and its checkpoint stays `7:9`

### Requirement: A mail push refused as it stands is held
The mail connectors SHALL tell a write the server refuses as it stands from one that may land later (pimdir SYNC §4), as neverest tells them: Graph, Gmail and a JMAP request by a status naming the request (400 to 499 but 401, 407, 408, 409, 412, 423, 425 and 429) that names no quota nor rate limit (Graph's `ErrorQuotaExceeded`, Gmail's `quotaExceeded` and `...LimitExceeded` reasons or `RESOURCE_EXHAUSTED`, a text naming a quota or a rate limit); a JMAP `Email/set` by its `notUpdated` or `notDestroyed` type, refused for `tooManyKeywords`, `tooManyMailboxes`, `blobNotFound`, `invalidPatch`, `invalidProperties`, `singleton`, `forbidden` and `tooLarge`, never for `notFound`, `willDestroy`, `overQuota`, `rateLimit` or a type io-jmap does not name; IMAP by a `NO` naming `CANNOT`, `PARSE`, `TOOBIG` or `NOPERM`, never a `BAD`, a `NO` naming no code or a state that passes (`OVERQUOTA`, `INUSE`, `UNAVAILABLE`). A marker, a delete, a move, a copy and an append so refused SHALL be answered refused (A change refused as it stands is held) after a 404 is taken as a message gone (A push converges on a message gone); every other failure SHALL fail the push as before.

#### Scenario: A marker the server cannot store
- GIVEN an IMAP server answering `NO [CANNOT]` to the `UID STORE` of a staged marker
- WHEN the sync pushes it
- THEN the mailbox's sync goes on, the change is held and logged, and later syncs leave it unpushed

#### Scenario: A full mailbox
- GIVEN an IMAP server answering `NO [OVERQUOTA]` to an append
- WHEN the sync pushes it
- THEN the push fails as before, and a later sync pushes it again

### Requirement: A JMAP answer holding an object it could not read is not whole
An `Email/query`, an `Email/get` and a `Mailbox/get` whose answer holds an object io-jmap could not deserialize (io-jmap 0.10's `unparsed`) SHALL fail with an error naming the method and how many objects went unread, where leaving it out would read as a message or a mailbox gone, as the whole call failed before io-jmap 0.10.

#### Scenario: A mailbox of a shape the app cannot read
- GIVEN a JMAP account whose `Mailbox/get` lists a mailbox whose name is no string
- WHEN the roster is read
- THEN it fails, and no mailbox is dropped for being absent from it

### Requirement: A folder's key escapes its own name
A Graph mail folder's and a JMAP mailbox's collection key SHALL be its path of names joined by `/`, ancestors first, each name with `%` written `%25` and `/` written `%2F`, so two folders never share a key. The mailbox's name a person reads (its stored collection name, the onboarding's mailbox list) SHALL be the path with those escapes undone, and every request SHALL address the mailbox by the key.

#### Scenario: A slash in a name
- GIVEN a top-level folder `A/B` and a folder `B` under `A`
- WHEN the roster is listed
- THEN they are two collections, keyed `A%2FB` and `A/B`, both shown as `A/B`

### Requirement: A JMAP message is named from its header bytes
A JMAP message's summary and link id SHALL be derived by io-pimdir's `derive_meta` from its raw header fields, the `headers` property of `Email/get` (RFC 8621 §4.1.3) joined into the header block a fetched body starts with, as an IMAP, Gmail or Graph message's are, never from JMAP's parsed `messageId`, `sentAt` or decoded `subject`. The size and the attachment mark SHALL stay the server's `size` and `hasAttachment`. `sentAt` SHALL still be asked for, as a step and a band page by it.

#### Scenario: A subject holding an encoded word literally
- GIVEN a message whose `Subject` encodes the text `=?utf-8?q?x?=`, and whose `Date` is in a military zone
- WHEN it is listed
- THEN its subject is `=?utf-8?q?x?=`, and its date and link id are those a fetch of the same bytes gives

### Requirement: An IMAP session out of step is opened again
A batched body `FETCH` that fails with part of its answer left unread on the connection (a body announced past its bound, a FETCH line naming no UID, a line past its bound, an answer ending before its tagged status, `BYE`) SHALL drop the connection and open it again, greeted and signed in, before any other command is written on it, so no command reads another's lines; the batch SHALL then be read one message after another, as a batch refused with `NO` or `BAD` is. A server whose batched FETCH line names no UID SHALL have every later batch of the session read one message after another. Every other IMAP command (LIST, SEARCH, SORT, a header or size FETCH, EXAMINE, SELECT, ENABLE, STORE, COPY, MOVE, EXPUNGE, APPEND) that fails with its answer part unread (a line no client can decode, a response past its bound, an end of stream or `BYE` before its tagged status, the connection failing under it) SHALL leave the session out of step, and the next command SHALL open the connection again, greeted and signed in, before it is written; a command answered `NO` or `BAD`, or `OK` with nothing named, leaves it in step. A session that cannot sign in again at once SHALL open again before its next verb.

#### Scenario: A LIST left part unread
- GIVEN an IMAP server answering a LIST with a line no client can decode before its mailboxes
- WHEN the roster is listed, then listed again
- THEN the first listing fails and the second lists each mailbox once, on a connection opened again

#### Scenario: A STORE whose connection died
- GIVEN an IMAP connection dying before a `UID STORE` is answered
- WHEN the marker is written again
- THEN it is written on a connection opened again and signed in, where it went out on a new connection nobody signed in on

#### Scenario: A body announced past its bound
- GIVEN an IMAP server answering a batch of three bodies with the second announced at 10 MB over a 65 KB bound, the rest of the answer following
- WHEN the bodies are read, then read again
- THEN both reads hand the three bodies whole, the connection opened again once
