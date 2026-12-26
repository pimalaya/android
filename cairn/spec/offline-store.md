---
cairn: spec
capability: offline-store
status: current
---

# Offline store

The app keeps one pimdir store for every account and every domain: `collections.kind` carries the media type (`message/rfc822`, `text/vcard`, `text/calendar`) and `collections.account` groups by account, so the merged view's two filter axes are columns rather than three databases. Bodies live in a content-addressed blob directory beside the database, referenced by hash and refcounted.

The schema is io-pimdir's canonical storage-v1 schema (pimdir storage-v1.0.0, schema version 1), handed to Java over JNI rather than transcribed; the statements run on it are the app's own text, the `pimalaya-android` shape, which SQLite 3.18 runs, so the store lives on the platform's own SQLite from Android 8.0 up and the app bundles none. The search index, index.db beside the store, is a second database on that same SQLite, written by io-pimdir's I/O-free refresh. The crate is taken with `indexer` and without `client` or `search`: compiling a second engine into every ABI would work against the app's first design goal.

Every collection is reconciled by io-pimdir's sync engine, so every collection carries bindings, staged writes and conflicts. A contacts collection is reconciled against two sources, the server and the phone, which the store holds as one item with one `bindings` row per source; mail and calendar have the one source each and are otherwise the same. Nothing replaces a collection's contents: a refresh reconciles it, which is what lets a write staged before it survive it.

### Requirement: The engine is io-pimdir's
The bridge SHALL run io-pimdir's sync, upgrade and mutate coroutines, and the app SHALL NOT depend on io-replica.

#### Scenario: A sync pass
- GIVEN an address book with a staged edit
- WHEN the app syncs it
- THEN `pimdir_sync` derives the push and the driver answers its requests

### Requirement: The store's shape follows the canonical schema
The store SHALL be created by the canonical storage-v1 schema alone (0001_init.sql and `init_store_meta`), served over JNI, and SHALL NOT reconcile, widen, narrow nor rebuild a store of another shape: a store a draft wrote is refused and none is migrated (STORAGE §4.2), and a store whose schema differs from the canonical text is refused as damaged. The statements it runs SHALL be the app's own shape, `pimalaya-android` (STORAGE §4.4: each canonical statement's name, parameters, columns and effect kept, its text free). A statement of the app's own SHALL name a body by its hash and join `objects` by id, never read or write an object pointer column (`items.object`, `conflict_object`, `bindings.base_object`, `conflict_object`, `shared_object`, `queue.object`) as a hash. The store SHALL record no shape: a store the canonical statement text wrote is the same store and opens.

#### Scenario: A pointer read by the app's own statement
- GIVEN a store whose items and bindings point at their bodies by `objects.id`
- WHEN any app read naming a body runs
- THEN it answers the body's 52-character name, never the id (`every_pointer_read_answers_a_hash`)

#### Scenario: A store whose index moved
- GIVEN a store holding an index the canonical text does not declare
- WHEN the app starts
- THEN the store is refused, not rebuilt

### Requirement: An item carries the standard's summary
The store SHALL record what a reader lists an item from in its kind's summary table and the people it names in `item_address`, as pimdir STORAGE Annex A defines them, written through the canonical statements. It SHALL NOT keep a summary convention of its own in the item row, and SHALL derive one through io-pimdir wherever the body is on hand: a calendar object listed from its server or the phone, or staged by the app, SHALL carry the summary and sort key its body derives.

#### Scenario: A card is written
- GIVEN a vCard with a `FN`, a `UID` and two `EMAIL` properties
- WHEN the app writes it
- THEN `contact_summary` holds its name, uid, kind and org, and `item_address` holds both emails under the `email` role in document order

#### Scenario: A message listed but not fetched
- GIVEN an IMAP envelope and no body
- WHEN the mail mirror writes the row
- THEN `mail_summary` holds the same fields the body's derivation would, built from the envelope

#### Scenario: A to-do listed
- GIVEN a CalDAV calendar holding a VTODO carrying `CATEGORIES:waiting,@home` and `PRIORITY:2`
- WHEN it syncs
- THEN `task_summary` holds its summary, its priority and both categories

#### Scenario: A summary the writer did not restate
- GIVEN an item whose summary is stored
- WHEN a write carries none
- THEN the stored summary is kept, on the same terms as the sort key

### Requirement: A placement no source binds is offered under its provisional handle
The store SHALL hand out `U+0001` followed by the link id as the handle of a placement the source does not bind (SYNC §2), and SHALL resolve that handle back to the identity it spells. A push SHALL name the resource by that identity, never by the provisional handle, and the binding SHALL take the name the server filed the create by, which a server may choose itself.

#### Scenario: A card staged for a book the phone has never seen
- GIVEN an item with no binding for the phone spoke
- WHEN that spoke loads the collection
- THEN the placement carries the provisional handle, and a row read under it resolves to the item

#### Scenario: The create is pushed
- GIVEN a staged create under its provisional handle
- WHEN the push offers it to the server
- THEN the resource is named after the card, and the binding takes whatever handle the push assigns

#### Scenario: The server files the create under a name of its own
- GIVEN a card created on the phone, pushed to a CardDAV server which files it under its own name and says so in `Location`
- WHEN the card is deleted on the phone
- THEN the next pass deletes the resource the server named, and the card is not listed back

### Requirement: One identity under two handles
A write resolving an existing `(collection, link_id, source)` binding to a different handle SHALL be refused, unless the same batch supersedes the handle it holds. The store SHALL NOT record the incoming handle in the bound one's place, and SHALL NOT freeze the item.

#### Scenario: A source reports one identity twice
- GIVEN a binding bound to `v1.vcf`
- WHEN an upsert of the same link id arrives under `v2.vcf` with nothing superseding `v1.vcf`
- THEN the write is refused and the binding keeps `v1.vcf`

#### Scenario: A handle-space rebuild
- GIVEN a batch dropping `v1.vcf` as superseded
- WHEN the same batch upserts the link id under `v2.vcf`
- THEN the binding is replaced and the item stays

### Requirement: A write batch applies in order
The store SHALL apply a write batch op by op in the order the engine wrote it (pimdir SYNC §10), as io-pimdir's own store does, and SHALL NOT hold drops back or cancel one against an upsert of the same handle. Only the stamps follow the batch's upserts, and an item's fate is settled from the whole batch: an item the batch created and left unbound is not stored, and a mail create a superseded drop released goes unless an upsert of the batch carried it on. An upsert naming no identity on a handle the batch dropped earlier continues the identity that handle held.

#### Scenario: A withdrawn pending create
- GIVEN a pending create with no base
- WHEN a removal writes its tombstone then a drop of its handle in one batch
- THEN the binding is gone and the item retained, with no second write

#### Scenario: A drop then an upsert of one handle
- GIVEN a bound item
- WHEN one batch drops its handle then upserts it
- THEN the item is present and bound

### Requirement: A rebuilt handle is not a removal
The store SHALL read a `rekeyed` drop as this row going and the item staying, on the same terms as a `superseded` one.

#### Scenario: A rebuilt spine
- GIVEN a collection whose handle space the remote renumbered
- WHEN the engine drops every old handle as `rekeyed` and upserts the new ones
- THEN no item is retired and no delete propagates to another source

### Requirement: A refresh keeps the bodies it does not restate
A write carrying no body SHALL keep the object the item already holds, and an item's level SHALL follow what it holds: meta with no body, full with one. A sync write of a message SHALL NOT take away a body the row holds: an upsert carrying no object at a lower level than the row's, neither a staged removal nor a conflict, SHALL keep the row's body and level, and the binding's base when it was that body, whatever the sync loaded before the body was filed (a reader opening the message, a download landing it). Only an explicit release (a narrowed window, a cross-linked body, a purge) SHALL free a message's body.

#### Scenario: A sync after a read
- GIVEN a message whose body was stored by opening it
- WHEN the mailbox is refreshed
- THEN the stored body survives the refresh

#### Scenario: A read during a sync
- GIVEN a pass that loaded a new message at meta and is pushing over the network
- WHEN the message is opened, its body stored, and the pass then writes it with new markers
- THEN the message keeps its body at full, the markers written

#### Scenario: An envelope with no body
- GIVEN a message the sync has just stored
- WHEN its row is read
- THEN it stands at meta

### Requirement: An action is a local write
Every action the reader takes in any domain SHALL be applied to the store alone and SHALL succeed with no network. Only a sync pass and the fetch of a message body SHALL reach a server.

#### Scenario: A marker written with the radio off
- GIVEN no network
- WHEN the reader marks a message read
- THEN the store records it, the list reflects it, and nothing is reported as failed

#### Scenario: An entry edited with the radio off
- GIVEN no network
- WHEN a calendar entry is saved
- THEN the agenda shows the edit and the push waits for the next sync

#### Scenario: The push is refused later
- GIVEN a staged write the server rejects
- WHEN the sync pushes it
- THEN the sync reports the refusal, the write staying staged

### Requirement: A pass asks what changed
Every domain SHALL enumerate a collection from the cursor its last pass stored, and SHALL report the round as incomplete so nothing it did not mention is retired. A collection with no cursor, or one whose cursor the server rejects, SHALL be enumerated whole. A body SHALL be read only for a member the merge asked about.

#### Scenario: A calendar nothing touched
- GIVEN a calendar synced once
- WHEN it is synced again with nothing changed
- THEN one REPORT carries the answer and no event body is read

#### Scenario: A mailbox nothing touched
- GIVEN a mailbox synced once against a QRESYNC server
- WHEN it is synced again with nothing changed
- THEN the select carries the answer and no envelope is fetched

#### Scenario: One member changed
- GIVEN a collection of five hundred members, one of them edited remotely
- WHEN it is synced
- THEN one body is read

#### Scenario: A cursor the server rejects
- GIVEN a stored cursor the server no longer accepts
- WHEN the collection is enumerated
- THEN the round falls back to a complete one and stores a fresh cursor

### Requirement: A pass opens its connections once
A sync pass SHALL open its connections when it starts and close them when it ends, and every verb it runs SHALL use them. It SHALL NOT open a connection per verb. A fan-out SHALL give each worker its own, a connection serving one caller at a time.

#### Scenario: A mail pass with changes to push
- GIVEN an account with three staged markers
- WHEN the mailbox is synced
- THEN one session carries the walk and all three writes

#### Scenario: A calendar pass
- GIVEN an account with three calendars
- WHEN the agenda is refreshed
- THEN one transport carries the calendar listing, every event listing and every write

#### Scenario: A fan-out
- GIVEN a push the contacts driver runs over several workers
- WHEN it runs
- THEN each worker has its own connection, none of them shared, and the round costs as many as there are workers

### Requirement: A mail session outlives the call that opened it
The bridge SHALL hold an IMAP session across native calls, connected and authenticated once, addressed by a handle the caller keeps and frees. Nothing on the bridge side SHALL hold a JNI reference between calls: the caller owns the transport and passes it back on every call. A run of commands on one mailbox SHALL select it once.

#### Scenario: A second command on one session
- GIVEN an open session
- WHEN a second verb runs on it
- THEN it sends its command without a greeting or an authentication

#### Scenario: A handle the caller has freed
- GIVEN a session that was closed
- WHEN a verb names its handle
- THEN it is refused rather than followed

### Requirement: A connection the server dropped is reopened once
An idempotent verb failing on a held session SHALL reopen it and run once more, and SHALL report the failure only if that fails too. A server idle timeout, a rebound NAT and a walk from wifi to cellular all end a connection under the app, so a held one is a hint and never a promise.

Submitting a message SHALL NOT be retried: a submission whose reply was lost is indistinguishable from one that never went, and running it again would send the message twice. Its failure SHALL leave the message in the outbox.

#### Scenario: An idle timeout
- GIVEN a session the server has since closed
- WHEN the next marker is written on it
- THEN the session is reopened and the write succeeds

#### Scenario: The reopen fails too
- GIVEN no network at all
- WHEN a verb runs on a held session
- THEN the failure is reported rather than retried forever

#### Scenario: A submission that failed
- GIVEN a server that accepted a message and then dropped the connection
- WHEN the drain reports it
- THEN nothing is sent a second time

### Requirement: A sync says what it is working on, in every domain
A running sync SHALL show, docked on top of the bottom navigation of every list the bottom bar shows, so it shows whichever list is open and however far it is scrolled, a dock naming what the pass is on: the account in a first line (*Starting the sync* before the pass reaches one), then a second line naming the engine's current step (*Downloading 42 messages*), after the domain where the pass runs several (*Syncing mail · Downloading 42 messages*) and the domain alone before a step is named, the count of accounts when there are several (*1 of 2*), over one thin bar on the dock's top edge. Showing, updating or hiding the dock SHALL move neither the app bar, nor the list's large title, search field, chips or rows; the extended add button SHALL shrink away while it shows, taking no tap, and grow back once it goes and no pass follows at once. On a tab whose first sync is still ahead (an account just connected), the add button SHALL stay away from the moment the tab shows, never showing before that sync has run. The three domains SHALL report alike, so a wait reads the same whichever one is being synced. The dock SHALL hide when nothing runs and SHALL NOT show on screens other than the lists. The app bar SHALL carry no part of it.

The bar SHALL be one progress over the whole pass, every account and every domain it runs, and SHALL never move back while the pass runs. Before it starts, the pass SHALL be sized in sections, one per domain and account, each weighing the collections stored for it, one at least, an account's mail step weighing one; a section SHALL fill its weight however many collections its listing turns up, and sections MAY fill at different speeds. Within a section, the pass SHALL tell how many collections it will run before the first one runs, and each collection SHALL fill its share as it lands; within it, a step moving items batch by batch, the members a listing did not carry being read or the contacts and events being written to the phone, SHALL fill part of that share, the download the first three fifths and the phone the rest where the domain has a phone mirror, the download all of it for mail; a calendar's steps only while that calendar runs alone; a mail step its bodies (A mail step counts the bodies it brings). The bar SHALL run indeterminate only before anything is counted, the dock then saying the sync is starting, and SHALL keep the determinate bar's track and height.

The dock SHALL NOT block the app: the lists, the reader and the composer stay usable while it runs, the lists refreshing when the pass ends. One pass SHALL run at a time, a pull or the drawer's sync asked for meanwhile doing nothing, and an account SHALL NOT be deleted while a pass runs. The dock's lines SHALL never be empty: they SHALL open saying the sync is starting, and SHALL follow the pass to the next account, domain and step once something is counted.

#### Scenario: A pass over every domain
- GIVEN the drawer's sync
- WHEN it moves from contacts to mail to calendars
- THEN the dock's second line starts with *Syncing contacts*, then *Syncing mail*, then *Syncing calendars*
- AND one bar fills once across the three

#### Scenario: A pass over several accounts
- GIVEN two mail accounts
- WHEN the mail pass moves from the first to the second
- THEN the dock's first line names the first account then the second, its count reads *1 of 2* then *2 of 2*, and the bar carries on from where the first left it

#### Scenario: The first frame
- GIVEN a sync the user has just asked for
- WHEN the dock shows, before any round trip
- THEN it says the sync is starting, over an indeterminate bar the size of the counting one

#### Scenario: A book's first download
- GIVEN an account of one CardDAV book of 230 contacts, mirrored on the phone, synced for the first time
- WHEN 115 of them have been read
- THEN the bar stands at three tenths
- AND writing them to the phone carries it on from three fifths to full, never back to empty

#### Scenario: Calendars side by side
- GIVEN an account of five calendars, two of them synced
- WHEN the others check the server or download at once
- THEN the bar stands at two fifths at least

#### Scenario: Scrolled to the end
- GIVEN the mail list scrolled to its last message
- WHEN *Load more* is tapped
- THEN the dock shows above the bottom bar, just under the button, naming the account and *Loading older mail*

#### Scenario: Nothing moves
- GIVEN the mail list at its top, its large title, search field and chips shown
- WHEN a pass starts, counts and ends
- THEN the dock shows and goes, the large title, the search field, the chips and the rows never moving, the add button shrinking away, untappable, and coming back

#### Scenario: Landing on a new account's mail
- GIVEN an account just connected, landing on its mail tab, whose first sync starts a moment after
- WHEN the tab shows and its first sync runs
- THEN the *New message* button does not show before that sync ends, and a dock following within a moment (the fill) keeps it away

#### Scenario: Reading while it runs
- GIVEN a sync running
- WHEN a message is opened, or a sync pulled for
- THEN the message opens, and no second pass starts

### Requirement: The sync dock opens onto the pass
Tapping the sync dock SHALL open a sheet showing the pass's overall progress, one row per account of the pass saying whether it is running (with its current line), next or done, and the pass's recent lines, newest first, each with its time. The lines SHALL be kept in memory for the pass under way only, at most the last 50, and dropped when the next pass starts. The sheet SHALL close on request and when the pass ends.

#### Scenario: Two accounts
- GIVEN a pass over two mail accounts, the first running
- WHEN the dock is tapped
- THEN the sheet shows the first account running with its line, the second as next, and the lines so far

### Requirement: The drawer's sync covers every domain
The drawer's sync SHALL reconcile contacts, then mail, then calendars, and SHALL report one failure at most, the contacts one first.

#### Scenario: A marker staged on the phone
- GIVEN a message flagged in the reader
- WHEN the drawer's sync runs
- THEN the flag is pushed to the server

### Requirement: A list's pull syncs what it shows
Pulling a list down SHALL sync that list's domain alone, and within it only the accounts and collections its filter shows, never an account that is off; the contacts pull SHALL also run the phone's pass. The drawer's sync SHALL take every domain, and every collection of every account that is on, whatever the filters hide.

#### Scenario: Pulling the agenda
- GIVEN two calendar accounts, one hidden by the filter
- WHEN the agenda is pulled down
- THEN only the shown account's calendars are synced, and no mail or contact is

#### Scenario: Pulling the Tasks list
- GIVEN calendar accounts holding to-dos
- WHEN the Tasks list is pulled down
- THEN the calendars are synced as the agenda's pull syncs them, and no mail or contact is

### Requirement: The filter offers what it can hide
The filter page SHALL list the accounts that are on and cover the domain on screen, each with its collections, and SHALL list the on-device book under its own entry on contacts alone. An account holding no collection of the domain SHALL NOT be listed.

#### Scenario: A contacts-only account on the mail list
- GIVEN an account connected for contacts alone
- WHEN the filter is opened over the mail list
- THEN the account is not listed

### Requirement: The app draws in its own palette
The app SHALL draw in its own palette, a pink accent over plum-tinted neutrals, in a light and a dark theme following the system setting, whatever the phone maker's theme: the page, the cards, the text, the dividers, the controls, the dialogs, the pickers and the home-screen widgets. Each tone SHALL keep to one role: the accent fills the main action, a switch that is on, today and a count, always under its own deep plum text and never under white; its mark tone draws small signs and lines (the unread dot, a focus ring, a progress, the open tab's icon); its ink tone the words one can press; a neutral grey whatever is picked, under an ink disc and a check; brick the failures and the removals; green what is synced or done. Cards SHALL be white with a hairline on a paper page, and a page where a message is read or written SHALL be white whole.

#### Scenario: Two phones
- GIVEN the app on two phones of different makers
- WHEN the mail list shows
- THEN both draw the same accent, page and card tones

#### Scenario: A primary button
- GIVEN either theme
- WHEN a Continue button shows
- THEN its label is in the deep plum on the accent, not white

#### Scenario: A refused sign-in
- GIVEN an account whose server refused its password
- WHEN the drawer opens
- THEN its card says to sign in again in brick on a brick wash, where a synced account says Synced in green

### Requirement: Titles are set in the brand's face
The page titles, the names heading a page, the dialog and sheet titles, the months and the drawer's wordmark SHALL be set in Bricolage Grotesque at weight 450, bundled with the app and its SIL Open Font License; every other text SHALL stay in the system's sans serif. Section headings SHALL keep their own case, never capitals.

#### Scenario: The oldest Android the app runs on
- GIVEN Android 8.0
- WHEN the mail list shows
- THEN its title is drawn at weight 450, the bundled file holding that weight alone

### Requirement: A save names itself
The editors' floating button SHALL carry a check and the word Save. While a conflict is left to settle it SHALL turn brick and carry its warning glyph alone.

#### Scenario: Editing an entry
- GIVEN an entry the user can write
- WHEN its page opens
- THEN the floating button reads Save beside its check

### Requirement: The bottom bar switches domains
A bottom navigation bar SHALL switch between mail, contacts and calendars, in that order, the one on screen on a neutral indicator, its icon in the accent's mark tone, mail carrying the count of unread messages among those listed. It SHALL show on the three lists only. The drawer SHALL open on the app's name beside a closing cross, then one card per account naming its address and the domains it covers, with a pill saying Deactivated when the account is off and otherwise when it last synced, then, fixed at the bottom, a line and the actions. Pressing a card SHALL open that account's settings. The drawer SHALL NOT list mailboxes. A list screen's bar SHALL carry the burger and SHALL NOT carry the domain buttons.

Each bottom navigation item's pressed and focused feedback SHALL stay within the selection indicator's pill, whether selected or not. The full item, including its label, SHALL remain the touch and keyboard-focus target.

#### Scenario: Pressing a navigation item
- GIVEN a selected or unselected bottom navigation item
- WHEN its icon or label is pressed
- THEN the ripple stays within the indicator pill and the whole item remains tappable

#### Scenario: Switching to the calendars
- GIVEN the mail list
- WHEN the calendars item of the bottom bar is pressed
- THEN the agenda is swapped in with no slide, the calendars item on the indicator

#### Scenario: An account that is off
- GIVEN an account switched off in its settings
- WHEN the drawer opens
- THEN its card's pill says Deactivated

### Requirement: A list opens on a large title
Every list screen SHALL open on a large title naming what it shows over a supporting line counting it, scrolling with the rows. The bar SHALL carry the same title only once the large one has scrolled out of sight. The list's add button SHALL be an extended one, a pencil on mail, a person-plus on contacts and a plus on the agenda, shrinking to its square glyph while the list scrolls down and growing its label back when it scrolls up.

#### Scenario: Scrolling the mail list
- GIVEN the mail list at its top
- WHEN it is scrolled past its large title
- THEN the bar shows the title, and the add button shrinks to its glyph

### Requirement: A list groups its rows into cards
Every list screen SHALL group its rows into rounded cards under a section header: mail by the day a message arrived, contacts by their letter with conflicts first under a header of their own, the agenda by the day an entry starts. Pressing a contacts letter header SHALL select that section, or clear it when it is all selected.

#### Scenario: Two days of mail
- GIVEN messages from today and from yesterday
- WHEN the mail list is shown
- THEN today's sit in one card under Today and yesterday's in another under Yesterday

### Requirement: A list bar carries its actions inline
Every list screen SHALL carry its actions as bar buttons with no overflow: on contacts the birthdays, the duplicate remover and one import/export button opening a menu of the two, then on every list the filter last, in the accent's mark tone while it hides anything. A list's search SHALL sit in its header, under the large title, not in the bar.

#### Scenario: The contacts bar
- WHEN the contacts list is shown
- THEN its bar carries birthdays, duplicates, import/export and the filter after the burger, and its search field sits under the large title

### Requirement: A deleted account takes its mail and calendars
Deleting an account SHALL drop its mailboxes and their messages, whatever its outbox still holds, and its calendars and their events. Its contacts SHALL move into the on-device book.

#### Scenario: Deleting a mail account
- GIVEN an account with synced mail
- WHEN it is deleted
- THEN none of its messages is listed

### Requirement: A placement's status is derived from the row
The store SHALL derive what a placement owes rather than store it, by the first rule that applies (pimdir SYNC §3): tombstone when the item is deleted and the source binds it, whatever conflict stands (the binding's `conflict_revision` carried, a server edit it names beating the delete), conflict when either the binding or the item is conflicted, created when the source binds it with no base or does not bind it at all, dirty when the flags differ from the base's, both known, or a mutable kind's body differs from the base's, clean otherwise. An item no source binds and the store holds no body for SHALL be projected for nobody. A placement holding no body SHALL project below full, whatever the stored level claims.

#### Scenario: A staged edit
- GIVEN an item whose body moved past the one its base holds
- WHEN the collection is loaded
- THEN the placement comes back dirty, which is what the merge derives its push from

#### Scenario: A message the reader opened
- GIVEN a stored message, an immutable kind, whose body a read filed
- WHEN the collection is loaded
- THEN the placement comes back clean, the bytes owing no upload

#### Scenario: A marker set that only reordered
- GIVEN a stored flag set naming what the base names, in another order
- WHEN the collection is loaded
- THEN the placement comes back clean

#### Scenario: A delete over a conflict
- GIVEN a card two sources changed differently, standing conflicted, that one source then deletes
- WHEN the collection is loaded for the other source
- THEN the placement comes back a tombstone, so the delete is pushed, and the item, once retained, keeps its conflict and both bodies

#### Scenario: A body a remote change dropped
- GIVEN an item whose object a refresh released
- WHEN the collection is loaded
- THEN the placement projects at most meta, so an upgrade refetches it

#### Scenario: An edit over a base the store never read
- GIVEN an item holding a local body over a binding whose base names a revision and no body
- WHEN the hydrate pass runs
- THEN that handle is among the ones it upgrades, which reads the base, the edit pushing only after (pimdir SYNC section 5)

### Requirement: A staged removal is a tombstone the load hands back
An item staged for removal SHALL be kept, marked, and SHALL be loaded back to the engine as a tombstone until a push has carried it. It SHALL leave every listing at once, and an edit after it SHALL revive it.

#### Scenario: The delete is derived
- GIVEN a bound item the reader deleted
- WHEN the collection is loaded
- THEN the placement comes back as a tombstone, which is what the merge derives its remove push from

#### Scenario: The row is not resurrected
- GIVEN a staged removal the sync has not carried yet
- WHEN the remote enumerate still lists the member
- THEN it is not read as one to add back

#### Scenario: An edit beats a delete
- GIVEN a staged removal
- WHEN the item is written again
- THEN the row is revived rather than left marked

### Requirement: An item's page groups its sections into cards
The contact editor and the entry page SHALL draw each section as one rounded card holding its label, its add action and its rows.

#### Scenario: A contact with two phones
- GIVEN a contact with two phone numbers
- WHEN its editor opens
- THEN the phones label and both numbers sit in one card

### Requirement: The contacts list selects like mail
A long press on a contact SHALL start a selection, its disc turning into an ink one under a check and its row into the grey of what is picked, with no checkbox on the row.

#### Scenario: Selecting a contact
- GIVEN the contacts list
- WHEN a contact is long pressed
- THEN its disc shows a check, its row turns grey and the bar shows the count

### Requirement: The three lists share one row
A contact row and an agenda row SHALL take the mail row's shape: a disc, then three lines, a hairline parting the rows of a card. A contact row SHALL lead with the name, then the first email or else the organization, as the store's summary holds them, and never a phone, which no summary holds (STORAGE Annex A.2, A.6), then its addressbook and account, naming a card an account holds before one on the device. An agenda row SHALL lead with the entry ended by when it starts, then the kind of entry by name and how long it runs, then its calendar and account.

#### Scenario: A contact on two cards
- GIVEN a contact held in the on-device book and in an account's addressbook
- WHEN the contacts list is shown
- THEN its row names that addressbook and that account

#### Scenario: A card with a phone and no email
- GIVEN a card holding a phone number and an organization, and no email
- WHEN the contacts list is shown
- THEN its row's second line is the organization

### Requirement: An empty list says so below its header
A list with nothing to show SHALL centre its empty state in the space its header leaves below it, clear of the search, the chips and the week card.

#### Scenario: An empty day
- GIVEN a day with no entry picked in the week card
- WHEN the agenda renders
- THEN the empty state sits under the week card, not behind it

### Requirement: Nothing reaches the store unnamed
Every member a listing carries SHALL arrive named (pimdir SYNC section 4). A DAV, Google or Graph contacts or calendar listing that answers handles and revisions SHALL be named before it reaches the engine: a member the source already binds at an unchanged revision by the link id the store holds, any other by its body, read 64 at a time and carried in the listing. A write naming no identity on a handle no binding holds SHALL be refused, and a handle bound to another link id SHALL have that binding retired first: a handle names one item per source.

#### Scenario: A new card on a CardDAV book
- GIVEN a book whose listing reports a card the store has never seen
- WHEN it is synced
- THEN the card lands named, with its body, in the same pass

#### Scenario: A resource replaced in place
- GIVEN a handle bound to one link id
- WHEN an upsert of the same handle carries another
- THEN the binding it held is retired and the handle binds the new identity alone

### Requirement: A round lands page by page
The store SHALL keep, per collection and source, the round under way (its scope, whether it lists only the band its coverage lacks, its resume cursor, the checkpoint a page handed) and the coverage the last closed round left, read and written through io-pimdir's canonical statements; it SHALL stamp every binding a page lists with the round's id, and hand the engine, while a round is open, the bindings no page stamped whose date is in its scope, or unknown on a round over its whole scope. A band round lists by a date filter that never returns an undated member, so its absence there SHALL NOT be read as a deletion. A store written before rounds recorded their kind SHALL gain the column on open, its open round reading as one over its whole scope.

#### Scenario: A round cut off
- GIVEN a round whose first page landed
- WHEN the collection is loaded
- THEN the round, its cursor, its scope and its kind come back with it

#### Scenario: An undated message across a widening
- GIVEN a message with no date the store binds
- WHEN a widening lists the band below the coverage
- THEN the message stays, and only a round over the whole scope or a delta can find it gone

### Requirement: A load carries each message's date
A store load SHALL carry each mail placement's `Date`, `Subject` and sender, and the size, attachment mark and invitation its body told, beside its state, which the bridge SHALL hand the engine as a summary holding those alone, and each file placement's summary row whole; a write handing a loaded summary back unchanged SHALL carry no summary, leaving the stored row alone. The engine reads the date to tell a placement in a round's scope from one outside it (SYNC section 5), the three to tell a listed member reusing a create's `Message-ID` from the create it lands, and the rest to keep what a held body told over what a listing states (SYNC section 6, Annex A.1, A.7).

#### Scenario: A sent copy listed by the server
- GIVEN a message sent from the app, its copy staged in Sent
- WHEN Sent's listing brings the copy the provider filed
- THEN the staged copy lands on it and is not pushed a second time

#### Scenario: A listing stating another size
- GIVEN a message whose body the store holds, its size read from it
- WHEN the server lists it with a size of its own
- THEN the stored size and attachment mark stay the body's

### Requirement: A local action is visible before any sync
Every action a user takes on an item (create, edit, flag, delete, send) SHALL be staged as a pimdir mutation, never as a direct row write, and SHALL show in every list it concerns at once, a relocation's target included. The bridge SHALL carry pimdir's `Move` and `Copy` beside `Add`, `Edit`, `SetFlags` and `Remove`, and the sync SHALL carry each staged change out as staged (pimdir SYNC section 4): a `Remove` naming a destination as a server move, one naming none as a server delete, an `Add` with an origin as a server-side copy and one without as an append, never one turned into another. A `Move` or a `Copy` of an item whose body the store does not hold SHALL be refused, staging nothing, unless the source staging it syncs the target, holding a binding or a checkpoint there (`collection_sources`, pimdir SYNC section 7), which the bridge states as `syncsTarget`. A connector that cannot carry one out, a relocation into another account's collection or any calendar relocation, SHALL reject it. A staged removal SHALL be listed nowhere. A row SHALL carry no mark of whether its change was pushed yet.

#### Scenario: A message deleted offline
- GIVEN a message in the inbox of an account with a trash
- WHEN it is deleted, offline
- THEN it shows in the trash at once, and no longer in the inbox
- AND the next sync moves it on the server

#### Scenario: A contact saved offline
- GIVEN no network
- WHEN a contact is created in an account's address book
- THEN it is listed at once, staged as an `Add`

### Requirement: The filter lists accounts and their collections
The filter SHALL be a page per domain listing each account that is on and covers the domain with a checkbox, and its collections indented below it with theirs: the mailboxes and the account's outbox, the calendars, or the subscribed address books, the on-device book listed as an account of its own. It SHALL be keyed by collection id and kept across restarts, per domain. A store with no kept filter SHALL show everything but, on a Gmail account, its trash and its spam, and on any other mail account listed for the first time, every mailbox but its inbox, each unticked the first time a roster lists it (a mailbox the server adds later included) and left as the user ticks it after; a mail account listed before this rule SHALL keep its ticks, its junk and trash aside. An account's checkbox SHALL read ticked when all its collections show, partly ticked when some do, unticked when none do or the account is hidden. Unticking an account SHALL hide it and keep its collections' own choices; ticking it back SHALL restore them, or tick them all when they tick none. Ticking a collection of a hidden account SHALL show the account with that collection alone. A Reset SHALL go back to the default. The boxes SHALL be checkboxes, not switches, to stay apart from an account's on and off. The bar's filter button SHALL read active only when something the default shows is hidden.

#### Scenario: Two accounts with an Archive
- GIVEN two IMAP accounts each holding a mailbox named Archive, their inboxes alone ticked
- WHEN one account's Archive is ticked and applied
- THEN the other account's Archive stays hidden

#### Scenario: An account unticked and back
- GIVEN an account with its Archive unticked
- WHEN the account is unticked, then ticked again
- THEN it shows again without its Archive

#### Scenario: After a restart
- GIVEN a calendar unticked
- WHEN the app is restarted
- THEN the calendar is still hidden, and nothing is hidden in mail or contacts beyond the default

#### Scenario: A new account
- GIVEN a Microsoft account just connected, and a Gmail one
- WHEN the filter is opened
- THEN the Microsoft account ticks its inbox alone, the Gmail one every label but Trash and Spam

### Requirement: Applying the filter syncs what it newly takes
The filter page SHALL hold its ticks as a draft, the lists behind it unchanged, until *Apply*, which keeps them; closing the page SHALL drop them. Applying SHALL start, under the sync dock and on Wi-Fi (once it is back otherwise), the first sync of every mailbox newly shown and never listed: its first chunk of about 50 newest headers, its own frontier where that chunk reached, its bodies downloaded after it; a mailbox listed before SHALL be caught up by the next pull. A book or a calendar newly shown SHALL start its domain's pull. A collection unticked SHALL be hidden and synced no more, by any sync, its bodies' download and the background fill included, its stored items kept and what it owes waiting for it.

#### Scenario: Ticking Sent on Microsoft
- GIVEN a Microsoft account whose Sent was never listed
- WHEN Sent is ticked and *Apply* pressed
- THEN Sent's newest messages are listed under the sync dock and their bodies downloaded after

#### Scenario: Closing without applying
- GIVEN Sent ticked on the filter page
- WHEN the page is closed by its cross
- THEN Sent is still unticked, and nothing syncs

### Requirement: An account that is off takes no part
An account's settings SHALL switch the account on and off. An account that is off SHALL NOT be synced by any sync (the drawer's, a list's pull, a first sync, the mail fill), SHALL NOT be listed by a filter, and its items SHALL NOT be listed. Its data SHALL stay stored, and switching it back on SHALL bring both back. The phone's mirror of its address books is local and SHALL be left as it is.

#### Scenario: A work account on the weekend
- GIVEN an account switched off in its settings
- WHEN the drawer's sync runs
- THEN the account is not contacted, its card says Deactivated, and no list or filter shows it

### Requirement: A role gives direct access across accounts
The mail list SHALL offer role chips, Inbox, Sent, Drafts, Trash, Junk and Archive, at most one on: a chip SHALL narrow the list to the mailboxes holding that role (pimdir's collection role, as the source states it) of the accounts the filter shows, ticked or not, a chip being a view of its own, and no chip on SHALL narrow nothing. The outbox holds no role. Gmail, listed as one account, SHALL hold the roles of its system labels (INBOX, SENT, DRAFT, TRASH and SPAM as inbox, sent, drafts, trash and junk); Gmail has no archive label, so Archive SHALL show none of its mail. Contacts and calendars SHALL offer a Default chip narrowing to the default collection of every shown account. A chip SHALL NOT sync by itself; a pull while it is on syncs what it shows.

#### Scenario: Every trash
- GIVEN three shown mail accounts, their trashes unticked
- WHEN the Trash chip is chosen
- THEN the list shows the three trashes merged, and nothing syncs

### Requirement: The source states a collection's default and whether it takes writes
Listing an account's calendars or address books SHALL say which one the source writes to when none is named, stored as pimdir's `default` role: JMAP `isDefault`, Graph's `isDefaultCalendar` and its default contacts folder, Google's `primary` calendar and its `myContacts` group. CalDAV and CardDAV state none. It SHALL also say which ones the user may not write into: JMAP `myRights`, Graph `canEdit`, Google's `accessRole` below writer; rights a source leaves unsaid SHALL read as writable. A contacts sync SHALL restate both for the account's books before it reconciles them.

#### Scenario: A source moving its default
- GIVEN a calendar the source named default
- WHEN the source names another one
- THEN the store's default role moves to it in the same listing

### Requirement: A new contact or event goes to the default collection
A collection SHALL be its account's default when its source states it and it is writable, else when it is the account's only writable one of its kind, else when the user set it so with "Set as default" on the filter page, which the app keeps and never writes to pimdir. A new contact or event SHALL go to the default of the account in view, the one account the filter shows, without asking. Otherwise the app SHALL ask, offering writable collections only, the default preselected; a single writable one on offer SHALL be taken without asking.

#### Scenario: A Google account
- GIVEN a Google account with several calendars
- WHEN an event is created
- THEN it goes to the primary calendar without asking

#### Scenario: A read-only calendar
- GIVEN an account with a read-only holidays calendar and two writable calendars, none named default
- WHEN an event is created
- THEN the two writable calendars alone are offered, and once one is set as default the next event goes there

### Requirement: Deleted items can be restored or purged
A drawer row SHALL open Deleted items: every item the store holds deleted, across mail, contacts and calendars, each with its summary, domain, account, last collection and deletion time, the items a source still binds first, then newest deletion first, shown 100 at a time. The app runs io-pimdir without `client`, so the list SHALL be read through pimdir's canonical `list_retained` statement, one collection a keyset page at a time, and ordered in memory. An item a source still binds SHALL say it is waiting for the server and offer no action. An item held as summary only SHALL say it is not stored on the device. An item whose body the store holds SHALL be restorable into a writable collection of its kind and account the user picks, its last one preselected (else the account's default), as a local creation of the stored body, byte for byte, the next sync uploads: back into its last collection it revives the retained row and its public id (STORAGE §11.1), elsewhere it is a new placement, a contact or event keeping its UID, a mail named from its body. A restore over an item the target holds live SHALL be refused. Mail SHALL be restorable on IMAP only, where the push appends a create with no origin, the restored message taking a new UID once uploaded, its link id being the handle; Graph, Gmail and JMAP SHALL refuse it, saying it is not supported for this account yet. The page SHALL show the space a purge releases and, on confirmation, purge every item retained until then and collect the bodies nothing references any more (`purge_retained_before`, `collect_garbage`), leaving the waiting items. No orphan blob walk SHALL run, since the app's writers take no io-pimdir staging lock. The Free space button SHALL carry the size the purge reclaims, as the summary line does.

#### Scenario: A contact deleted by mistake
- GIVEN a contact deleted and synced
- WHEN it is restored from Deleted items into its address book
- THEN it shows in the address book at once, and the next sync uploads it

#### Scenario: A mail never opened
- GIVEN a deleted mail whose body was never fetched
- WHEN Deleted items lists it
- THEN it shows, says it is not stored on the device, and offers no restore

#### Scenario: A mail in Latin-1
- GIVEN a deleted IMAP message opened once, its body in an 8-bit charset
- WHEN it is restored into its mailbox
- THEN the stored body is the bytes the server sent, and the next sync appends them

#### Scenario: Free space
- GIVEN retained items and one waiting for the server
- WHEN Free space is confirmed
- THEN the retained items and their bodies go for good, and the waiting one stays

### Requirement: A sync that went through says nothing
A sync that went through SHALL NOT pop up a report: no count of what came in or went out, no count of messages sent from the outbox, no count of conflicts left, the lists showing what the pass brought and a conflicted row carrying its own mark. A pull turned down because a background run holds the sync SHALL say nothing either, that run's dock already showing. A failure SHALL still open its error dialog, a parked round its question (A round finding most of a collection gone asks first), and a delete or a move held for the server its notice, once (A message is deleted into the account's trash): an action held on the phone is never silent.

#### Scenario: A quiet pass
- GIVEN a contacts pass bringing three cards and leaving one conflict
- WHEN it ends
- THEN no toast shows, and the conflicted contact carries its mark in the list

### Requirement: The process holds one store
Every caller in the process, the activity, the sync adapters, the background job, the phone queue and the time-zone receiver, SHALL share one store (`PimdirDb`) and one card store, so no call leaves a connection pool open behind it.

#### Scenario: A phone sync
- GIVEN an address book mirrored on the phone
- WHEN the system runs its sync adapter
- THEN the adapter uses the process's store, and no SQLite connection is reported leaked

### Requirement: A write records the revision the server holds
A pushed create or edit SHALL record the revision the server holds the item at: the ETag the write answered, read as the string it is (quotes of its own included), or, when the write answered none, the one a read of that member answers. A read that fails SHALL leave the revision unknown and SHALL NOT fail the write.

#### Scenario: A server answering no ETag
- GIVEN a CalDAV server that answers a PUT with no ETag
- WHEN an entry created on the phone is pushed, then deleted on the phone
- THEN the pass after the delete pushes it, rather than reading the listing as a change made elsewhere and pulling the entry back

#### Scenario: An ETag carrying quotes
- GIVEN a Google Calendar event edited on the phone, whose new ETag is `"3583433504310878"`
- WHEN the edit is pushed
- THEN the binding's revision is `"3583433504310878"`, the one the next listing names, and a delete staged after it is pushed

### Requirement: A bound member keeps its identity
A contacts or calendar driver SHALL name a member its source already binds by the identity the store files it under, whatever identity its body states now, so the store never retires an item for its body alone.

#### Scenario: Google rewrites a card's UID
- GIVEN a card created on the phone, which Google stored with its UID rewritten to its own id
- WHEN the card is edited elsewhere while the phone stages an edit of its own
- THEN the two edits merge onto the same card and the merge is pushed, rather than the card being replaced and the phone's edit dropped

### Requirement: A scoped load reads what it names
A load scoped to some handles or link ids SHALL read those rows alone, whatever the length of the list: the list SHALL be bound through the `temp.param` table (STORAGE §4.4) on the connection that reads it, never widened back to the whole collection, and a handle scope SHALL seek the source's bindings by handle rather than walk the collection. An unbound row SHALL still be reached under the provisional handle of its link id.

#### Scenario: A listing page of a thousand
- GIVEN a mailbox of 275k messages
- WHEN a round's page of 1000 members is loaded by handle
- THEN 1000 placements come back, read by key, and the page costs what it holds rather than the mailbox

### Requirement: A delta loads what owes a push
A delta's load (`owing`, pimdir SYNC §10) SHALL read the rows of the handles it names, of the bindings `list_owing_bindings` names and of the items `list_lacking_items` names, by link id, never the whole collection, so a delta costs what moved rather than the mailbox; a round's last page and a rekey still read the whole collection.

#### Scenario: A delta among rows in sync
- GIVEN a collection of rows in sync with their base and one create no fetch based yet
- WHEN a delta naming one of the rows in sync loads
- THEN that row and the create come back, and no other (PimdirStorageTest `anOwingLoadAnswersWhatItNamesAndWhatOwesAPush`)

### Requirement: A flag set's system flags are the row's bits
A placement's or a base's flag set SHALL be written whole, in the row's own write: its system flags (`\Seen`, `\Answered`, `\Flagged`, `\Draft`, `\Deleted`, each by its exact bytes) as `marks` and `base_marks`, and every other flag as `items.keywords` and `bindings.base_keywords`, sorted bytewise and joined by one space, `\seen` included (STORAGE §13). The bridge SHALL compute both (`PimdirSql.flags`, io-pimdir's `codec::marks_to_int` and `codec::keywords_to_text`), refusing a flag the store cannot hold. An unknown set SHALL write `0` and `''`. Every read SHALL answer the bits and the keywords as one set. No Java reads which flag is which, and no Java builds the keywords text.

#### Scenario: A read message round-trips
- GIVEN a message listed `\Seen`
- WHEN its write lands and the list reads it back
- THEN its row holds bit 1 and no keyword, and it reads `\Seen` (BodyLossRacesTest, DeletedItemsTest)

#### Scenario: A set mixing system flags and keywords
- GIVEN a placement written with `$Forwarded`, `work`, `\Seen` and `\seen`
- WHEN it is loaded back
- THEN it reads the four, its row holding bit 1 and the keywords `$Forwarded \seen work` (PimdirStorageTest `aFlagSetIsReadBackWhole`)

### Requirement: A store write is never read through a cursor
A write SHALL run as a statement and count what it changed (`changes()`), its `RETURNING` clause dropped, never stepped through a cursor: a cursor runs its statement again each time it refills its window, so a delete read through one runs again past its first window. A purge whose pins a statement would return SHALL leave them to the collector's recount.

#### Scenario: Narrowing a large account
- GIVEN 120k messages below a new bound
- WHEN the bound is narrowed
- THEN all 120k are collected once and counted, in one pass

### Requirement: A deep read seeks where it lands
A keyset page, the frontier's dates and the body plan SHALL state the bound their cursor implies on the sort key, so the index serves them from the cursor down rather than from the newest row. A count with no attachment chip SHALL NOT read the summary. A page reached with no page above it read (a fling) SHALL read from the start of the day its first row falls on, by the per-day counts the list already holds, paying for that day's rows ahead of it and no more.

#### Scenario: A fling to the end of a million messages
- GIVEN a merged list of 1M stored messages
- WHEN it is flung to its last page
- THEN that page reads from its own day, in milliseconds

### Requirement: A body filed ahead of its write keeps its file
A body moved into the blob store before the write naming it (a downloaded message) SHALL be pinned from before it is moved in until that write has returned, and a collector SHALL NOT unlink a pinned body, leaving it for a later run. A collector SHALL read an object gone and unlink its file inside a transaction of its own, so no writer is between filing a body and committing its row. A write recording a body already filed SHALL be refused when the file is missing, the batch rolled back and the body still owed.

#### Scenario: A download racing the last reference to the same bytes
- GIVEN a message downloading a body whose bytes another message holds
- WHEN the other message drops them, its collector running before the download's write lands
- THEN the file stays, and the downloaded message holds its body once the write lands

#### Scenario: A body whose file is missing
- GIVEN a write recording a downloaded body whose file is not in the blob store
- WHEN it is applied
- THEN it is refused, and the message stays at meta, its body owed

### Requirement: The app takes no lock on its store
The app SHALL NOT take the owner lock nor the staging lock of pimdir STORAGE §8, a stated departure from that section: the store lies in the app's private directory, which the platform opens to no other user id, and the app runs as one process, its services and its background job in it, so no other process can own, stage into or collect the store, and a lock on the open file excludes nothing inside its holder. Within the process the app's own locks hold what §8 asks of an owner's handles: one sync at a time (`Locks.takeSync`, taken by the foreground passes and by the background job, which skips while another runs), one pass per collection (`Locks.collection`), and one writer (`Locks.store`). A component declared in a process of its own would void this requirement: the locks are then owed before it ships.

#### Scenario: The background job meets a sync of the open app
- GIVEN a pass of the open app holding the sync lock
- WHEN the background job starts
- THEN it takes no pass and writes nothing, and runs at its next schedule

### Requirement: A store of another version is not opened
The app SHALL create its store at storage-v1 (`store_meta.format_version`, schema version 1, a `store_id` and an `incarnation` by the canonical text, `derivation` 3) and record `sync_version`, sync-v1, with the first engine write. It SHALL decide whether an existing store opens by io-pimdir's rules for an owner (STORAGE §4.2, §6) over facts read off the file read-only, and SHALL NOT read, write, reconcile nor migrate a store a draft, another program, another schema version or another sync version wrote: start-up stands aside on a screen, and the background job, the sync adapters and the time-zone receiver do nothing. No store a 0.x io-pimdir wrote, every pimdir draft's, is ever migrated: the app is reinstalled over a new store. A refusal for the store's `format_version` SHALL say which of the two is the earlier, by STORAGE §4.2's order (none, then drafts by number, then releases by major, io-pimdir's `PimdirFormatOrder`), or that the order reads neither, and the screen SHALL word its advice by that order: a store a later version wrote asks for an update and is never offered for deletion; any other asks for a reinstall. The app states its conformance as `storage-v1.0.0 owner (own statement text), sync-v1.0.0 engine` (STORAGE §17).

#### Scenario: A store the previous release wrote
- GIVEN a store at storage-draft-17, which every build on io-pimdir 0.20 wrote
- WHEN the app starts
- THEN it opens on the reinstall screen, its reason `store-version (storage-draft-17, earlier than this app's storage-v1)`, and nothing in the store is written

#### Scenario: A store a later version wrote
- GIVEN a store at storage-v2 or a later release
- WHEN the app starts
- THEN it opens on a screen asking for an update of the app, never for its reinstall, its reason naming the store's version later than the app's, and nothing in the store is written

#### Scenario: Sync state a sync draft wrote
- GIVEN a store at storage-v1 whose `sync_version` is sync-draft-15
- WHEN the app starts
- THEN it opens on the reinstall screen, and nothing in the store is written

### Requirement: The store's writer opens first
Opening the store SHALL configure its writing connection before write-ahead logging gives the pool its readers, so no reader is opened, nor caches the schema, before the store's tables exist. The writer SHALL erase what it deletes (`secure_delete`) and trust no function the schema names (`trusted_schema` off, where its SQLite has the setting, 3.31 and later). The journal mode SHALL be set once, when the store is created (STORAGE §8): an existing store SHALL open in write-ahead logging from its first statement, the platform setting it no other mode.

#### Scenario: A first launch
- GIVEN no store on the device
- WHEN the app starts and lists its collections
- THEN the store is created on its writer alone, and no statement fails for a table it lacks

#### Scenario: A later launch
- GIVEN a store the app created, in write-ahead logging
- WHEN the app starts, the search index attaching the store
- THEN no other journal mode is asked of it, nothing logs "database is locked", and the file stays in write-ahead logging

### Requirement: A body is named by its content and checked before use
The blob store SHALL file a body under its BLAKE3 name, one shard level deep (`objects/<hash[0:2]>/<hash>`), checking the name before any path is built, and SHALL write it by renaming a temporary with `RENAME_NOREPLACE`, or, below Android 11 (whose system call filter lacks `renameat2`) and where the kernel refuses the flag, by creating the name exclusively and copying the temporary into it, never by a hard link, which Android's SELinux policy denies an app on its own files, nor by a rename that replaces: a name already held keeps what holds it. It SHALL follow no link under objects/, and SHALL check a body against its name before serving, parsing, pushing or copying it, moving one that fails into quarantine/. A write finding its name held, by the rename or the exclusive create refusing it or before writing at all, SHALL keep the file there only once it checks against the name (STORAGE §5): a file failing it, a link or a part a crashed copy left among them, is moved into quarantine/, the app's renames and moves serialised so no move takes a file another of its writers is still filing, and the body is filed again. A message opened in the reader, and an attachment extracted from one, SHALL be read from the stored file by the bridge, which follows no link and hashes the bytes it read, before it parses them or writes any part out, against the name the row gives the body: bytes failing it are a distinct outcome (`failing`), on which the file is moved into quarantine/ and the message fetched again as one the phone does not hold.

#### Scenario: A message opened over a part a killed copy left
- GIVEN a stored message whose file holds only its first bytes, which still parse as a message
- WHEN the message is opened, or one of its attachments is
- THEN nothing of that file is shown, it is moved into quarantine/, and the message is fetched and filed again

#### Scenario: A message body downloaded on a device
- GIVEN Android 15 refusing `link` to the app
- WHEN a sync downloads a message
- THEN its body is stored and the message reads offline

#### Scenario: Two writers of one body
- GIVEN a body filed under its name
- WHEN another writer files the same name
- THEN the first file stays and the temporary is deleted

#### Scenario: A damaged file under a body's name
- GIVEN a file under a body's name holding other bytes, a part a crashed copy left
- WHEN a sync or a download writes that body
- THEN the file is moved into quarantine/, never unlinked, and the body is stored under its name

### Requirement: A queued action is read strictly
Every row the app appends to the queue SHALL match its payload schema (STORAGE §15.3, payloads/), checked before anything is written. A message to send SHALL be queued as Annex B.2's `submit`: `source`, `from`, `rcpts` and `subject` alone, the message the row's body; it SHALL be anchored on the collection its sent copy belongs to, the account's sent mailbox, or on the account's outbox when the account marks none; what the outbox lists (the `Message-ID`, the subject and the date) SHALL be derived from the message, never added to the payload. The drain SHALL judge each row's payload as io-pimdir judges it, valid, malformed or unknown (`payload_outcome`), before handing anything over: a malformed row, one of a known action stating no integer `v` among them, is parked whole, naming what is malformed, and an unknown one, another action or another integer `v` of a known one, is skipped, read no further, left pending and untouched. A submission SHALL go out with the envelope its payload states. The reserved prefix `unconfirmed: ` SHALL be the statements' alone (STORAGE §13, §15.2): a submission whose outcome is unknown SHALL be parked by `unconfirm_action`, which writes the prefix, counts the attempt and writes nothing over an action the owner applies itself, and a failure SHALL be parked by `park_action` with its reason handed over whole, the statement recording one that begins with the prefix behind `failed: `. The app SHALL write neither prefix itself, and SHALL read the first only to tell an unknown outcome from a refusal.

#### Scenario: A message queued from an account with a sent mailbox
- GIVEN an account whose roster marks a sent mailbox
- WHEN a message is sent from it
- THEN its row is anchored on that mailbox, the outbox lists it, and the next mail pass of that account hands it over

#### Scenario: A sent mailbox the server drops while a message waits
- GIVEN a message waiting, anchored on the sent mailbox
- WHEN a roster no longer lists that mailbox
- THEN the mailbox stays until the message is settled, and the roster's other changes are written

#### Scenario: A row of the earlier payload
- GIVEN a queued submission carrying `messageId` and `sortKey` and no `source` nor `rcpts`
- WHEN the drain runs
- THEN the row is parked, listed as refused with the member it lacks, and the rows behind it go out

#### Scenario: A later producer's row
- GIVEN a queued row stating `v: 2`
- WHEN the drain runs
- THEN it stays pending, its attempts and error untouched

#### Scenario: A server's refusal beginning with the reserved prefix
- GIVEN a submission the server refuses with a text beginning `unconfirmed: `
- WHEN the drain parks it
- THEN the row's error reads `failed: unconfirmed: ` then the text, and the outbox shows it as refused, never as one that may have gone

### Requirement: A binding keeps what it agreed with the item
Every binding SHALL record in `bindings.shared_object` the body it last agreed with the shared item (STORAGE §5, SYNC §9): moved by an upsert carrying a body the item settled on, never by one carrying none nor one leaving the item conflicted, and pinned as the base is (refcount, recount, collector), so it outlives the item's own body.

#### Scenario: A pull at meta
- GIVEN a card whose binding agreed on its body
- WHEN a pull takes the body away
- THEN the binding still names the body and the body stays stored

### Requirement: Two sources changing one item diverge
The store SHALL merge a source's upsert of a mutable kind into the shared item by io-pimdir's cross-source rules (SYNC §9): a change one source made flows in, and two sources having changed the item differently diverge, the item keeping its body, recording the incoming one in `items.conflict_object` and standing conflicted for every source, the write reporting the upsert's handle in `Written.conflicted`. A load SHALL report in `Loaded.folded` each placement of a mutable kind whose item holds a body another source folded in since its binding last agreed with it (its `shared_object`, else its base, as `PimdirHub::folded` reads it), so a server edit meeting it is the collection's divergence, settled by its policy, never the source's own conflict. A message never diverges.

#### Scenario: A card the phone edited, loaded for the server
- GIVEN a card the phone edited and the store took, the server binding still agreeing with the body before
- WHEN the engine loads the server's collection
- THEN the card is reported folded for the server, and for the phone not

#### Scenario: A card edited on the phone and on the server
- GIVEN a card the phone edited and the store took
- WHEN the server's listing brings its own edit of the card
- THEN the card keeps the phone's body, records the server's and reads as conflicted, and nothing is pushed over either

### Requirement: A body no item keeps is kept retained
A body a collection's conflict policy did not adopt (SYNC §9: the item's own body `prefer-incoming` replaced, the upsert's `prefer-existing` refused, the diverging body a fill settled, or a local edit a pull dropped), and the body a retained row of a mutable kind held when an upsert carrying none revived it (STORAGE §11.1), SHALL be kept as a retained item keyed by the identity minted over the upsert's handle (`dup:<link>#<handle>`, minted again over a held key), with a public id of its own, the item's flags, deleted and retained by the upsert's source, its summary the held row, the upsert's or the one its body derives, and the write SHALL report it in `Written.overruled`. A write whose policy took the upsert's body over the item's SHALL also report the upsert's handle in `Written.adopted`, a pull, and one whose policy kept the item's body apart from it in `Written.refused`, no pull (SYNC §9). The revived row SHALL hold no body, at the level its upsert states, for the upgrade to fetch. The verdict is read off the facts io-pimdir's hub reads (`PimdirHub::reconcile_content`), which keeps its own record to the crate.

#### Scenario: A file restored on its server
- GIVEN a file the store retains with its body after its server deleted it
- WHEN the server lists it again at a new revision, with no body
- THEN the file revives holding none, at meta, its old body kept as a retained item of its own, and nothing is pushed

#### Scenario: A collection preferring the incoming body
- GIVEN a card collection whose policy something else set to prefer-incoming, the card changed on two sources
- WHEN the second change lands
- THEN the card takes it, and the body it replaced is kept as a retained item and reported overruled, the handle reported adopted

### Requirement: A round finding most of a collection gone asks first
A round whose listing names no member while the store binds some, or finds more than half of at least 20 bound members absent (SYNC §5, §8), SHALL park rather than remove them, and the app SHALL say so once the pass ends, naming each collection and how many of its items the server no longer lists, offering to remove them too or to keep them. Removing them SHALL run the next sync of those collections accepting the absences; keeping them SHALL leave the round parked, decided again by the next pass.

#### Scenario: A calendar the server emptied
- GIVEN a calendar of 40 entries the server now lists empty
- WHEN a sync ends
- THEN the 40 entries are still there and a dialog says the server no longer lists them, offering Remove and Keep

### Requirement: A narrowed round enumerates its collection
A mail round whose listing a date filter narrowed, the server's or the app's own check of a date other than the `Date` header (Graph's `sentDateTime`), SHALL say so on every page, and its last page SHALL hand every handle the mailbox holds, read with no date filter: IMAP `UID SEARCH ALL`, JMAP `Email/query` filtered by the mailbox alone and paged until the `total` the server states or, stating none, an empty page, Graph the folder's message ids, Gmail the label's ids with no query. An enumeration ending short of the total its server states SHALL be handed as none. A member the narrowed listing did not name SHALL be retired only when this enumeration does not name it either, and never by a round handing none. The engine (io-pimdir 0.14, sync-draft-13) reads the enumeration alone: a member it lacks is absent whatever its date, and a round handing none finds nothing absent.

#### Scenario: An undated message under the download window
- GIVEN a Gmail label holding a message received before the round's `after:`
- WHEN the round's last page lands
- THEN the message stays, the label's ids naming it

#### Scenario: A JMAP server stating no total
- GIVEN a JMAP mailbox of 1,200 messages under the download window, on a server whose `Email/query` states no `total`
- WHEN a round's last page lands
- THEN its enumeration names all 1,200, and none the round left unlisted is retired

#### Scenario: A Graph message sent before the window and dated in it
- GIVEN a Microsoft 365 message whose `Date` lies in the download window and whose `sentDateTime` lies before it
- WHEN the round walking the delta's first pass under that window lands its last page
- THEN the message stays, the folder's ids naming it

### Requirement: The store's statements run on Android 8's SQLite
Every statement the app runs on the store SHALL prepare and run on SQLite 3.18 as Android 8.0 builds it (no `RETURNING`, upsert, `UPDATE ... FROM`, `STRICT` nor JSON), the store tests running on that build. A statement 3.18 lacks a construct for SHALL be the canonical one's effect in several statements run in order under its one name, in one transaction, never one at a time by its caller. No SQL SHALL be written in Java.

#### Scenario: A summary written twice
- GIVEN a message whose summary the store does not hold
- WHEN a listing writes it, then a later one restates it with no invitation
- THEN the row is inserted, then updated, keeping the invitation the first write stated

#### Scenario: A store the previous build wrote
- GIVEN a store created by io-pimdir's canonical statement text at storage-v1
- WHEN this build starts
- THEN the store opens, and its rows are read and written by the app's statements

### Requirement: The store's SQL holds to the oldest platform SQLite
Every statement and migration the app runs SHALL prepare on SQLite 3.18 built as Android 8 builds it, with no JSON and no FTS5.

#### Scenario: A newer syntax slips in
- GIVEN a statement using `RETURNING`
- WHEN the unit tests run
- THEN the floor test fails, naming the statement

### Requirement: The index shares the store's SQLite
The app SHALL write and query index.db on the same SQLite as the store, and SHALL link no SQLite into its native library.

#### Scenario: A search during a sync
- GIVEN a sync writing the store and the index refreshing after it
- WHEN the user searches
- THEN one SQLite in the process holds both files, and the search answers once the refresh's current chunk commits

### Requirement: The index is the app's own shape over FTS4
The app SHALL keep a search index, index.db beside the store, in a shape of its own named `pimalaya-android` in `index_meta.shape` (pimdir SEARCH §2), at search-v1: the canonical index on SQLite 3.18, ordinary FTS4 tables in place of FTS5 over text io-pimdir folded, `unicode61` with `remove_diacritics=0` and prefixes of 2 and 3, a placement naming its body by `object.id`, and no `chunk`, `thread` or `split` table. A snippet SHALL be cut from the body, and a thread's span SHALL be read from the store. The flag table SHALL hold keywords alone; `is:` and a `tag:` naming a system flag SHALL read `items.marks` as the store holds it. The app SHALL serve the canonical index statements its bridge binds and no others. It SHALL record in `index_meta.extraction` the revision of SEARCH §6 io-pimdir extracts under and in `index_meta.extractor` its own revision then io-pimdir's. It SHALL refuse and leave as it is an index of another shape or a later version, and rebuild one of its shape at an earlier version (versions ordered as SEARCH §2 says: drafts by number, every draft below every release, releases by major; one of no form the order reads refused), under another tokenizer or schema, recording another extraction or extractor, or built from another store. The index SHALL be refreshed by io-pimdir's refresh at start, after each engine write batch and at the end of each sync, a run of at most 200 rows of the store's feed per transaction, each run a deferred transaction that takes no lock of the store.

#### Scenario: A sync writing while the index refreshes
- GIVEN a refresh run reading the store
- WHEN a sync writes a page to the store
- THEN the write goes through, the run holding no lock on the store

#### Scenario: A fresh install
- GIVEN no store on the device
- WHEN the app first starts and the index refreshes
- THEN the store is created before the index reads it, and index.db holds its `index_meta` after that first start

#### Scenario: An index another program built
- GIVEN an index.db whose `index_meta.shape` is `canonical`
- WHEN the app opens its index
- THEN it neither reads, writes nor deletes it, and the mail search answers from the sender and subject alone

#### Scenario: An index extracted by an earlier build
- GIVEN an index of this shape whose `index_meta.extractor` names another revision
- WHEN the app opens its index
- THEN the index is rebuilt, every body extracted again

### Requirement: A search's days are the index's zone's
A date term of a search (pimdir SEARCH §8.1) SHALL read a day, a month, a year, `today` and `yesterday` from midnight in the zone `index_meta.floating_zone` states, the phone's zone the refresh wrote, a day a transition moves lasting 23 or 25 hours; a relative amount (`1d`, `2w`) SHALL stay the instant that long before now. A bound no instant of a four-digit year states SHALL be open: a start before `0000-01-01T00:00:00Z`, an end past `9999-12-31T23:59:59Z`. An index stating no zone SHALL read them in UTC, and one stating a zone the time zone database does not know SHALL refuse the query.

#### Scenario: Today turns over at the phone's midnight
- GIVEN an index stating `Europe/Paris` and an event at 00:30 on 1 January 2027 there (23:30Z the day before)
- WHEN `date:today` is searched at 2026-12-31T23:30:00Z
- THEN the event is found, 1 January having started in Paris; at 22:30Z it is not

#### Scenario: A range to the year 9999
- GIVEN mail dated in 2026
- WHEN `date:2026..9999` is searched
- THEN it answers what `date:2026..` answers

### Requirement: The store runs on the platform SQLite
The app SHALL open every database it owns, the pimdir store and the index included, on the platform's `android.database.sqlite`, the store's statements in the app's own shape (`pimalaya-android`) over the canonical schema, on every Android it supports (API 26 and up).

#### Scenario: An Android 8 device
- GIVEN a device whose platform SQLite is 3.18
- WHEN the app creates the store and the index
- THEN both are created, and every statement runs, on the platform SQLite

### Requirement: The store's writer syncs every commit
The store's writing connection SHALL run with `synchronous = FULL` (STORAGE §4.1) once write-ahead logging is on, whatever the platform's default under logging, read back on the writer, run again outside a transaction when it reads below, and the store refused when it still does (the owner's ruling of 2026-11-19), the app checking it as it checks a store of another draft, before any entry point uses the store, and standing aside on the refused-store screen worded for it (`store-sync`: the phone, not the store, and reinstalling does not help), SHALL set `trusted_schema` off where the platform's SQLite has it (3.31 and later), and the store SHALL log the SQLite version it runs on as it opens.

#### Scenario: A build whose default is NORMAL
- GIVEN a device whose platform syncs write-ahead logs NORMAL by default
- WHEN the app opens its store
- THEN the writer syncs at every commit, and the log names the SQLite version

#### Scenario: A SQLite that does not apply the pragma
- GIVEN a device whose writer still reads below FULL after the pragma, run twice
- WHEN the app opens its store
- THEN the app shows the refused-store screen saying the phone cannot keep its data safely, never crashing, and the store is never written below FULL

### Requirement: An incompatible store blocks start-up
The app SHALL refuse to start on a store a draft wrote, of another version or another schema, or one it cannot open, saying the store's version is not compatible and the app must be reinstalled without keeping its data, and SHALL neither read nor write it.

#### Scenario: A store from an earlier test build
- GIVEN a store written before the app's own shape, with `STRICT` tables
- WHEN the new build starts
- THEN it shows the incompatible-version screen, and the store's files are untouched

### Requirement: The contacts list reads the summaries and the index
The contacts list SHALL read its rows from the store's summaries (STORAGE Annex A.2, A.6): a card's name its `FN`, else its first email, else its organization; its first email; its organization; its kind; and SHALL read no body to list, filter or search. What the Has filter tests beyond an email and an organization (a phone, a postal address, a birthday, a photo) and a card's categories SHALL be what the search index recorded of its body (pimdir SEARCH §6, `object` and `object_category`), the categories offered as the index folds them; with no index, or one refused, they SHALL be read off the bodies as before. The search SHALL keep a card whose name, email or organization holds the words, or which the index finds the words in as a query of SEARCH §8 (`kind:contact`), its notes and phones included. A merged row SHALL be marked diverged by comparing its cards' bodies only when they differ byte for byte, each body's comparison kept for the process. The birthday peek SHALL read the bodies of the cards the index records a birthday of alone.

#### Scenario: A card whose body is unread
- GIVEN a card whose body is not in the blob directory
- WHEN the contacts list loads
- THEN it lists the card under its name and first email

#### Scenario: A note
- GIVEN a card whose note alone says `met at the crag`
- WHEN `crag` is searched
- THEN the card is listed

### Requirement: A calendar or task save names what it read
A save of a calendar entry or a task (its page, a Clarify step, a list tick, a batch action, an occurrence delete, a split, a move to another calendar, a delete) SHALL reach the item by its current handle at write time and SHALL name the body it read (`if_match`, a remove or a move checking it in its own transaction), so a sync that bound or changed the item meanwhile makes the save refused, never applied over it. A refused save SHALL merge three ways (the body read, the body the save would write, the body the sync left): a clean merge is saved, a collision opens the entry page's conflict mode with both values, nothing stored until settled. A batch action SHALL skip and report an item whose merge collides; a task's completion alone is re-applied, last writer winning. Leaving a conflict page with an unsaved edit SHALL ask first. Contacts are not covered yet (change guarded-contact-updates).

#### Scenario: A task page saved after the sync filed it
- GIVEN a task page open on a task created on the phone
- WHEN a sync pushes the task and the page is then saved
- THEN the save lands on the task as Google now names it

#### Scenario: Both sides changed the notes
- GIVEN a task page open while a sync brings new notes for it
- WHEN the page saves different notes
- THEN the conflict page offers both notes and nothing is stored until the user picks

#### Scenario: Each side added a category
- GIVEN an event page adding "work" while a sync adds "home"
- WHEN the page saves
- THEN the event carries both categories, saved without asking

### Requirement: A renamed statement parameter fails where it is bound
Binding a statement by name SHALL refuse, before anything is run, a call that names a value no statement run under that name takes, neither as a parameter nor as a list slot, while leaving one of its parameters unnamed: what a parameter renamed under its caller looks like, which SQLite would run on NULL. Either alone SHALL bind as before, a parameter the caller does not name binding NULL and one map of values serving several statements.

#### Scenario: A parameter the standard renamed
- GIVEN a caller naming `until` for `release_before`, whose parameter is `before`
- WHEN the statement is bound
- THEN the call is refused naming `until`, and nothing is released

#### Scenario: An optional parameter left out
- GIVEN a caller of `release_before` naming its collections and no bound
- WHEN the statement is bound
- THEN it binds, the bound NULL

### Requirement: A message shares its public id only with a row that agrees
A message filed under a stated key SHALL take the public id a row of its kind already holds under that key only when that row's summary states the same subject, date and sender (STORAGE §9, §9.1, `seq_for_link_any`), a create made from another message being read by the summary it is given; a row stating another, or holding no summary, SHALL leave it to draw an id of its own. A card, an event, a task or a file SHALL share as before.

#### Scenario: A Message-ID reused by another message
- GIVEN a message stored in one mailbox, and another message of the same `Message-ID` and another subject listed in a second mailbox
- WHEN the second is written
- THEN it draws a public id of its own

#### Scenario: One message in two mailboxes
- GIVEN a message stored in the inbox
- WHEN the same message, of the same subject, date and sender, is listed in the archive
- THEN both rows hold one public id

### Requirement: A member naming another message is keyed apart
A mail upsert stating a key on a handle its source does not bind SHALL be filed under a key minted over that handle (`dup:<key>#<handle>`, minted again over a key a row or an upsert of the batch holds) when the row the collection holds under the stated key, live, a tombstone or retained, is one the source does not bind whose summary states another subject, date or sender, or, retained, another size where both state one (STORAGE §9, §14; SYNC §6). It SHALL NOT join, land nor revive that row. A create staged under the stated key's provisional handle SHALL move to the minted key's. A row holding no summary, and an upsert stating none, say nothing against.

#### Scenario: A trashed Message-ID reused
- GIVEN a message deleted from a mailbox, its row retained with its body
- WHEN the mailbox's listing brings another message under the same `Message-ID`, with another subject
- THEN the new message is a row of its own, holding no body yet, and the retained row keeps its body and its subject

### Requirement: An item retired while held elsewhere is purged
An item a batch's delete left bound by no source SHALL be purged, its pins released, when the batch ends with it still retained and its account holding the same key live in another collection: with the retiring body, or, the row holding none, at all, a message only in a row whose summary agrees with its own (STORAGE §11.1, `held_elsewhere`). Any other retired item SHALL stay retained. The purge SHALL be settled once the whole batch applied, so an upsert of the batch reviving the row keeps it.

#### Scenario: A message moved on the server
- GIVEN a message stored with its body in the inbox and in the archive
- WHEN the inbox's listing no longer names it
- THEN the inbox row is gone, Deleted items does not list it, and the archive row keeps the body

#### Scenario: A message deleted on the server
- GIVEN a message stored in the inbox alone
- WHEN the inbox's listing no longer names it
- THEN its row is retained, and Deleted items lists it

### Requirement: A lookup answers every holder with its summary
A lookup of link ids SHALL answer, for each, every row of the account holding a body under it that checks against its name, each with the body's hash and size and the subject, date and sender its mail summary states, none of the three for a row holding no mail summary; the app SHALL NOT choose among them, the engine linking a body only from a row agreeing with the message (SYNC §6). A message's lookup SHALL answer no holder under a derived key.

#### Scenario: A reused Message-ID
- GIVEN an account holding a body under a key, its summary stating one subject
- WHEN a message of that key and another subject is upgraded
- THEN the lookup answers the holder with its subject, and the body is fetched rather than linked

### Requirement: A flag change states the set it was made from
A marker toggled on a message, and a delete marking it `\Deleted`, SHALL be staged with the set the store held when it was read (`base`), so the engine applies the change alone to the set held when it is staged (SYNC §7). A message whose markers nobody read has no base: its staged set SHALL replace the set whole. A sent copy taking its provider's markers SHALL replace the set whole.

#### Scenario: A marker landed between the read and the tap
- GIVEN a message read as unflagged and unread, which a sync then marks read
- WHEN the star tapped on the earlier reading is staged
- THEN the message is flagged and still read

### Requirement: A killed writer's temporaries are unlinked
Once per process, off the main thread, the app SHALL unlink every period-prefixed regular file of objects/ and of its shard directories, following no link, but those a writer of the process is still to move, and SHALL flush each directory it unlinked in (STORAGE §5, §11.5). A write creating a shard directory SHALL flush objects/; a write keeping a name it found held SHALL flush the shard directory before the row naming the body commits; the collector SHALL flush the shard directories it unlinked in before it answers.

#### Scenario: A writer killed inside its copy
- GIVEN a temporary a killed process left in a shard directory
- WHEN the app starts
- THEN the file is unlinked, and a temporary a download is writing meanwhile is left

### Requirement: A submission handed over leaves its receipt
Acknowledging a submission the account's sending server accepted SHALL, in the one transaction removing its queue row and releasing its body's pin, record the row's receipt (STORAGE §15.5, `record_receipt`): its id, the collection it was queued on and no item, its sent copy being filed by a later sync. A row already gone SHALL record nothing. A submission withdrawn SHALL record none, which is how a producer following the row tells the two apart (§15.4): one deleted from the outbox, one of an account being removed, and one anchored again on the outbox, which goes on under a row of its own. A receipt SHALL be kept seven days after it was recorded, the older ones dropped (`prune_receipts`) in the transaction recording the next.

#### Scenario: A message sent
- GIVEN a message waiting in the outbox, anchored on the account's sent mailbox
- WHEN a mail pass hands it over and the server accepts it
- THEN its row is gone and `load_receipt` answers its id with that mailbox and no item

#### Scenario: A message deleted from the outbox
- GIVEN a message waiting in the outbox
- WHEN the user deletes it
- THEN its row is gone and no receipt names it

### Requirement: A message's date is stored in one shape
The store SHALL hold a message's `date` as an instant in UTC at seconds precision under the `Z` designator (`2026-08-01T10:00:00Z`), or none, the only texts the schema takes (STORAGE §13, Annex A.0). Every mail summary the Java write binds crosses the bridge first, and the bridge SHALL hand it a date of that shape alone, by io-pimdir's own test (`usable_date`): a date stated otherwise, a fraction of a second, an offset, an empty text, SHALL cross as none, as io-pimdir stores it, and the write SHALL NOT be refused for it. The app's connectors state every date in that shape already.

#### Scenario: A summary dated with an offset
- GIVEN a message staged with a summary dated `2026-10-07T10:00:00+02:00`
- WHEN the engine's write lands
- THEN the row is written, its summary holding no date, and the message is in every scope

### Requirement: A part key stands for one message
The app SHALL record no stand-in and no `attachment` reference for a body stored under a `Message-ID` another row of the account holds another body under, a message whose summary does not agree with its own on subject, date and sender (STORAGE §11.1, §14.3, `key_of_another_message`): a `part:` key is built over the `Message-ID` alone, so the keys are the other message's, whose stand-ins and references SHALL be left as they are. One disagreeing holder is enough. The same message held under another form, its summary agreeing, SHALL record its parts as before.

#### Scenario: A second edition under the first one's Message-ID
- GIVEN a message stored with its three attachments, and another message of the same `Message-ID`, another subject and another sender, listed in a second mailbox
- WHEN the second message's body is downloaded or opened
- THEN no stand-in and no reference is added, and the first message's three stand as they were

### Requirement: The reader lists the stand-ins the store records
The attachments the reader lists, and the store records stand-ins from, SHALL be read by io-pimdir's walk of the message's parts (STORAGE Annex A.1, §14.3): the parts making the attachment mark, each with its section, name, type and decoded size, the mark shown being that walk's. A part SHALL be opened by its section from the message read as Annex A.1 reads it: each entity's `Content-Type`, `Content-Disposition` and `Content-Transfer-Encoding` from their first occurrence, a multipart nothing closes closed by the end of its entity, the line break the message ends with being the missing delimiter's, and no entity left unsplit, so a part opens to the octets its stand-in states.

#### Scenario: A message cut short
- GIVEN a `multipart/mixed` message ending after its second part's last line, with no closing delimiter
- WHEN it is opened
- THEN its second part is listed as an attachment and opens to its content without the line break the message ends with

#### Scenario: A part stating its fields twice
- GIVEN a part stating `Content-Disposition: attachment; filename="first.csv"` then `Content-Disposition: inline; filename="second.pdf"`, base64 then 7bit
- WHEN the message is opened
- THEN the part is listed as first.csv and opens to what its base64 decodes to

### Requirement: The sync vectors run through the app's load and write
The app SHALL run every case of the sync vectors of the io-pimdir it pins (pimdir SYNC §11) in a host test, on a store of its own over Android 8.0's SQLite: the case's rows seeded by the standard's own statements and plain SQL, never through the write under test; its run driven by io-pimdir's engine through the coroutines the bridge's sync, upgrade and mutate exports build, every load, lookup, verification and write served by the app's storage half and the remote scripted from the case on the wire a connector answers; its pushes, events, failure, park and rows compared as §11 says. Under format 7 a binding's `refusal` and `refused_key` are seeded and compared, and a `Refused` outcome is fed back with its reason; under format 8 an object stating `row` false is seeded as its file alone; under format 11 a run's `unlisted` count is compared. A case the app does not pass SHALL be listed beside the test with its reason, as `fails` when the app runs it and departs from it, as `unbound` when the bridge states no such verb, option or mutation or the case binds another kind of owner, and the test SHALL fail when a listed case passes, an unlisted one fails, a case listed unbound binds, an unlisted one cannot be bound, or a listed one is not among the vectors. The counts at io-pimdir 1.0.0 read 242 cases (format 11): 184 pass, none fails, 58 are unbound. While a case fails, the app's `sync-v1.0.0 engine` statement stands short of SYNC §12 by it.

#### Scenario: A rule the Java write lacks
- GIVEN a vector whose expected rows the Java write does not leave
- WHEN the host tests run
- THEN the suite fails naming the case and each row that differs, unless the case is listed with its reason

#### Scenario: A listed case that starts passing
- GIVEN a case listed `fails`
- WHEN a change of the load or the write makes it pass
- THEN the suite fails until the line is taken off the list

#### Scenario: A pin bringing a new case
- GIVEN an io-pimdir whose vectors hold a case the list does not name
- WHEN the host tests run
- THEN the case runs, and the suite fails if it fails or cannot be bound

### Requirement: A load states the copies it offers
A store load SHALL name, as `offered`, each placement it projects as a create for an item the source does not bind: a copy the store offers it of an item another source holds (pimdir SYNC §3, §9). An item under a `hash:` key, which asserts no identity another source could hold, SHALL be offered to none. Every other create is the source's own, pending or delivered, which alone the engine reports a member minted apart from (`Disagreed`, SYNC §6).

#### Scenario: A message another source holds
- GIVEN a message one source binds, and a second source listing another message under its `Message-ID`
- WHEN the second source syncs
- THEN the member is filed under a key of its own and reported added, and no create of the second source is reported disagreeing with it

### Requirement: A page closes its listing only when it says so
The bridge SHALL hand the engine a listed page as its connector states it: a page saying it is not the last while handing no cursor SHALL NOT be read as the last. The engine refuses it before its write, the round left open on the cursor the page before landed, where closing on it would have dropped every member no page reached (pimdir SYNC §4, §5). A page stating neither closes its listing, as a connector that does not page answers.

#### Scenario: A page that neither ends nor resumes
- GIVEN a round whose first page landed with a cursor, and a second page stating `last` false and no cursor
- WHEN the second page is listed
- THEN the sync fails, the round stays open on the first page's cursor, and no member is dropped

### Requirement: A change refused as it stands is held
A change a source's server refuses as it stands (pimdir SYNC §4) SHALL be answered to the engine `Refused` with the server's text, which the engine records on the binding the change was pushed for and holds while it derives the same change, under the same key, reporting it every run (SYNC §5); any other failure SHALL stay a rejection, pushed again by the next run. A failure that is not the change's own SHALL be no refusal: the transport's, credentials refused (401, 407), a lock another client holds (423) or a quota exceeded (SYNC §4). A create the store offers a source binding nothing of the item, refused, SHALL be bound as that source's pending create with its refusal, the engine's upsert written before the refusal (SYNC §5). The store SHALL record a refusal by the canonical `refuse_binding` and clear one by `clear_refusal`, after the batch's upserts and stamps, the reason scrubbed of credentials (STORAGE §18) before it crosses to Java, and SHALL hand the source's refusals on every load (`list_refusals`). A sync report SHALL carry each refusal once with its reason, and the app SHALL log it; no screen shows it yet. Every source answers so: mail (mail, "A mail push refused as it stands is held"), contacts (carddav-sync, "A contact push refused as it stands is held"), calendars and tasks (calendar, "A calendar push refused as it stands is held").

#### Scenario: A change the server will never take
- GIVEN a staged change whose push the server refuses as it stands
- WHEN a sync pushes it
- THEN the refusal is recorded on its binding and logged, and the next sync pushes it not again while it is the same change, logging it again

#### Scenario: The change moves on
- GIVEN a refusal standing on a message's binding
- WHEN the user stages another change of it and its push is accepted
- THEN the refusal is cleared

#### Scenario: A copy offered to a source that refuses it
- GIVEN a card one source holds, offered as a create to a second source binding nothing of it
- WHEN the second source's server refuses the create as it stands
- THEN the card is bound to the second source as its pending create carrying the refusal, and the next sync holds it rather than pushing it again

#### Scenario: A failure that may pass
- GIVEN a staged change whose push fails on a 401, a 407, a 423 or a quota exceeded
- WHEN a sync pushes it
- THEN no refusal is recorded, and the next sync pushes it again

### Requirement: An item's link id follows STORAGE §9
A card's, an entry's and a task's link id SHALL be the key pimdir STORAGE §9 assigns from the hint io-pimdir derives from its bytes (Annex A.2 to A.4): the `UID` verbatim when it is not empty once trimmed of spaces and tabs, `esc:` before a `UID` beginning with a reserved prefix (`alt:`, `hash:`, `dup:`, `part:`, `file:`, `esc:`), the `hash:` fallback over the bytes for none. The bridge SHALL hand the engine that key for every member a server or the phone lists or fetches, and the app SHALL stage a create under it; io-pimdir's engine takes the key verbatim and mints a second member under one key in a collection apart (`dup:<key>#<handle>`). A member its source already binds keeps the key the store holds (A bound member keeps its identity), a stated departure from §9's retiring of a `hash:` key that changes under its handle. A create SHALL be pushed under its stated `UID` (the one leading `esc:` stripped), and a create keyed by a key the writer derived (`hash:`, `dup:`, `alt:`) under a fresh name, never under the key.

#### Scenario: A UID that looks like a derived key
- GIVEN a server card whose `UID` is `hash:0123`
- WHEN it is listed
- THEN its link id is `esc:hash:0123`

#### Scenario: A blank UID
- GIVEN a server card whose `UID` is spaces, and one with no `UID`
- WHEN they are listed
- THEN each link id is `hash:` and sixteen hexadecimal digits

### Requirement: A DAV body is stored as served
A CardDAV or CalDAV body SHALL be stored and hashed as the bytes its server sent, whatever their encoding. The bridge reads a multiget's body as io-webdav hands it, as UTF-8 text with each ill-formed sequence replaced by U+FFFD; a body holding U+FFFD SHALL be read again by GET, whose bytes are the server's, and bytes that are not UTF-8 SHALL cross the bridge in base64 beside the text the phone is shown, the text read lossily. A phone edit or an app edit of such a body SHALL NOT be pushed: the app edit is refused before it is staged, the phone's rows are put back from the store, and any add or update whose stored body is not UTF-8 is answered refused at the push; each is logged. (As decided by the owner, Q2.)

#### Scenario: A Latin-1 vCard 2.1
- GIVEN a CardDAV server answering a card holding the byte 0xE9
- WHEN the card is read
- THEN the store keeps those bytes under their hash, and an edit of the card is refused rather than written to the server

### Requirement: A relocation stating its member's handle lands its create
When an accepted relocating remove states the handle its member took in the destination (`PimdirPushResult::assigned`: an IMAP `COPYUID`, a Graph move's new id), the store SHALL apply the engine's `LandPlacement` in the batch recording the outcome: the provisional create's binding moves to the stated handle, based on the flags the relocated member carries (the base of the member removed, which the operation states), the item's body and the outcome's revision (`land_binding`). When the source already binds that handle in the collection, the store SHALL record the create delivered instead (pimdir SYNC §4).

#### Scenario: A message moved on IMAP
- GIVEN a message moved into Trash, the server answering `COPYUID` with UID 812
- WHEN the push's outcome is written
- THEN Trash's create is bound under 812 at once, never withdrawn for a later listing to bring (MailMoveTest `aMoveStatingItsCopyUidLandsTheTargetCreateOnIt`)

#### Scenario: A flag change staged before the move
- GIVEN a message flagged on the server, its flags changed on the phone, then moved before a sync, the server answering `COPYUID`
- WHEN the push's outcome is written
- THEN the landed create's base holds the flags the server held, so the next sync pushes the phone's flags instead of pulling the server's back over them (sync vector 214)

### Requirement: A binding keeps the server's object id
A mail binding SHALL record the id its server gives the message's content, as the source last stated it with the member's meta (`bindings.server_object_id`): Gmail's message id, JMAP's `Email/id`, Graph's message id; an IMAP source states none (io-imap reads no `EMAILID`). A load SHALL hand it back, and a lookup SHALL answer each holder with the id its binding of the asking source states. Two bindings of one source stating different ids SHALL never share a body by link id (pimdir SYNC §6).

#### Scenario: Two messages sharing a Message-ID
- GIVEN two messages with one `Message-ID`, subject, date and sender, each stating its own server id, one held in full
- WHEN the other is upgraded
- THEN its body is fetched, never linked from the first (MessageIdNamingTest `twoMessagesStatingTheirServerIdsNeverShareABody`, vectors 199 and 200)

### Requirement: A copy or a move into a collection no source syncs is refused
A copy or a move SHALL stage its create under the source syncing its target, the run's own where it syncs it (a server-side copy), another otherwise (no origin), and SHALL be refused with `target-unsynced`, staging nothing, when no source syncs the target (SYNC §7). A mailbox the roster declares is synced by the server source from the roster's read on (A roster registers every mailbox its server declares), and so is a book (A roster registers every book its server declares), so a move or a copy into one no pass listed is the server's own, carrying its origin. No app path stages a card's copy or move as one today (the books dialog places a card as a membership row or a fresh create): the rule holds at the store for any that comes.

#### Scenario: A message moved into a mailbox never listed
- GIVEN an Archive the roster declares, the filter leaving it unticked and no pass having listed it
- WHEN a message is moved into it
- THEN the move is staged as the server's own create, its tombstone naming the Archive as its destination (MailMoveTest `aBodilessMoveIntoAMailboxNeverListedIsTheServersOwn`)

#### Scenario: A card copied or moved into a book never listed
- GIVEN a Home book the roster declares, unsubscribed and never listed, read by a contacts pass or an account's commit
- WHEN a card of a synced book is copied or moved into it
- THEN its create is staged in Home under the server source, a move tombstoning the card it leaves (CardMoveTest `aCardCopiedIntoABookNeverListedIsTheServersOwn` and `aCardMovedIntoABookNeverListedIsTheServersOwn`, AccountCommitTest `aBookCommittedUnsubscribedTakesACopy`)

#### Scenario: A message moved into a collection no source registered
- GIVEN a mailbox the store holds no binding nor `sources` row in, as a store written before its roster registered it
- WHEN a message is moved or copied into it
- THEN the move is refused (`target-unsynced`), the message staying where it was and nothing staged in the mailbox (MailMoveTest `aMoveIntoAMailboxNoSourceSyncsIsRefused`, vector 229)

#### Scenario: A card copied into a book no source registered
- GIVEN a book no roster declared, held by the store with no binding nor `sources` row
- WHEN a card is copied into it
- THEN the copy is refused (`target-unsynced`), nothing staged in the book (CardMoveTest `aCardCopiedIntoABookNoSourceSyncsIsRefused`)

#### Scenario: A card copied into a book another source syncs
- GIVEN a book only another source syncs
- WHEN a card is copied into it
- THEN its create is staged under that source, carrying no origin, so that source uploads the body the store holds (vectors 227, 228, 230)

### Requirement: A roster registers every mailbox its server declares
Each time a mail roster is read, the server source SHALL be recorded as syncing every mailbox it declares, ticked or not, as io-pimdir's `PimdirSourceStore::register` records one (STORAGE §15.6): in one owner write, each collection ensured, then a `sources` row with no checkpoint where the source holds none, a row held keeping its checkpoint. Gmail's All Mail and the outbox, which the server declares no mailbox for, SHALL NOT be registered. A registered row SHALL change nothing a pass lists or downloads: what a pass syncs is the filter's, and a row with no checkpoint, coverage or round reads as no sync state at all, so a registered mailbox's first pass, once ticked or pulled under its chip, is a full listing.

#### Scenario: A trash the filter leaves unticked
- GIVEN an account's first roster, its trash quieted by the filter
- WHEN a pass runs
- THEN the trash is registered under the server source and nothing of it is listed or downloaded

#### Scenario: A mailbox synced before
- GIVEN an inbox whose last round left a checkpoint
- WHEN the roster is read again
- THEN the inbox keeps its checkpoint, its next pass a delta

### Requirement: A roster registers every book its server declares
Each time an address book roster is read (an account's commit, the re-fetch of books a schema rebuild dropped, every contacts pass), the server source SHALL be recorded as syncing every book it declares, subscribed or not, its server switch on or off, as io-pimdir's `PimdirSourceStore::register` records one (STORAGE §15.6), in the roster's own owner write: each collection ensured, then a `sources` row with no checkpoint where the source holds none, a row held keeping its checkpoint. A pass's read, which leaves the roster as it is, SHALL register only the declared books the store holds. The on-device book and a book's phone spoke SHALL NOT be registered under the server. A registered row SHALL change nothing a pass lists or downloads: what a contacts pass syncs is the subscription and its switches, and a row with no checkpoint, coverage or round reads as no sync state at all.

#### Scenario: A book left unsubscribed
- GIVEN an account's commit, its Home book left unsubscribed
- WHEN the books are stored
- THEN Home is registered under the server source and nothing of it is listed or downloaded (AccountCommitTest `aBookCommittedUnsubscribedTakesACopy`)

#### Scenario: A store written before the rule
- GIVEN a store whose books were stored before they were registered
- WHEN a contacts pass reads the roster
- THEN every declared book the store holds is registered, a book synced before keeping its checkpoint and a book never listed holding no sync state (CardMoveTest `theRosterRegistersAndListsNothing`)
