package org.pimalaya.mail;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.content.Context;
import android.database.Cursor;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.pimalaya.account.MergedFilter;
import org.pimalaya.account.PimDomain;
import org.pimalaya.calendar.CalendarEngine;
import org.pimalaya.calendar.RemoteAccount;
import org.pimalaya.client.Account;
import org.pimalaya.client.AccountClient;
import org.pimalaya.client.CalendarClient;
import org.pimalaya.client.Clients;
import org.pimalaya.client.ContactClient;
import org.pimalaya.client.Flags;
import org.pimalaya.client.MailClient;
import org.pimalaya.client.MailPage;
import org.pimalaya.client.MailRequest;
import org.pimalaya.client.MailSession;
import org.pimalaya.client.MailWire;
import org.pimalaya.client.Mailbox;
import org.pimalaya.client.MessageRef;
import org.pimalaya.client.OfflineClient;
import org.pimalaya.client.PimalayaException;
import org.pimalaya.client.SyncReport;
import org.pimalaya.pimdir.HeldActions;
import org.pimalaya.pimdir.ItemFixtures;
import org.pimalaya.pimdir.PimdirAccount;
import org.pimalaya.pimdir.PimdirCollections;
import org.pimalaya.pimdir.PimdirDb;
import org.pimalaya.pimdir.PimdirHash;
import org.pimalaya.pimdir.PimdirStorage;
import org.pimalaya.pimdir.PimdirSummary;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;

import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * Every mail action is a pimdir mutation shown at once, synced as staged.
 *
 * <p>A move as a server move, a removal as a delete for good, a create as a
 * copy or an append, never one as the other (local-first-actions). The real
 * bridge, engine and store, the server's verbs recorded rather than sent.
 */
@RunWith(RobolectricTestRunner.class)
public class MailMoveTest {
    private static final String EMAIL = "jane@example.com";

    private Context context;
    private PimdirDb pimdir;
    private ItemFixtures fixtures;
    private MailStore store;
    private String accountId;
    private String inbox;
    private String trash;
    private String sent;

    /** A mail driver recording its server verbs, listing what it is told. */
    private class Server extends MailClient {
        final List<String> calls = new ArrayList<>();
        JSONArray listed = new JSONArray();

        /** The handles the server no longer holds: a write on one is a 404. */
        final Set<String> gone = new HashSet<>();

        /** The handles a write on which the server refuses as it stands. */
        final Set<String> refusing = new HashSet<>();

        /** The page a mailbox lists, by name, else {@link #listed} as a round. */
        final Map<String, JSONObject> pages = new HashMap<>();

        /** The UID a relocation of a handle states it took ({@code COPYUID}). */
        final Map<String, String> copyUids = new HashMap<>();

        /** The account's driver, on this server. */
        final MailEngine engine;

        Server() {
            this(null);
        }

        /** A server whose driver holds {@code session}, null for none. */
        Server(MailSession session) {
            this(session, accountId);
        }

        /** A server of {@code account}, its driver holding {@code session}. */
        Server(MailSession session, String account) {
            engine =
                    new MailEngine(
                            pimdir,
                            new Clients(
                                    new AccountClient(), new ContactClient(),
                                    new CalendarClient(), this, new OfflineClient()),
                            session,
                            account);
        }

        @Override
        public MailPage enumerateMailbox(MailSession session, String mailbox, MailRequest request) {
            if (pages.containsKey(mailbox)) {
                return MailWire.page(pages.get(mailbox));
            }
            try {
                return MailWire.page(new JSONObject()
                        .put("items", listed)
                        .put("vanished", new JSONArray())
                        .put("complete", true)
                        .put("last", true)
                        .put("checkpoint", "cp"));
            } catch (JSONException failure) {
                throw new AssertionError(failure);
            }
        }

        @Override
        public String relocate(MailSession session, MessageRef message, String target) {
            refuseGone(message.id());
            calls.add("relocate " + message.mailbox() + " " + message.id() + " " + target);
            return copyUids.get(message.id());
        }

        @Override
        public void copy(MailSession session, MessageRef message, String target) {
            refuseGone(message.id());
            calls.add("copy " + message.mailbox() + " " + message.id() + " " + target);
        }

        @Override
        public void destroy(MailSession session, MessageRef message) {
            refuseGone(message.id());
            calls.add("destroy " + message.mailbox() + " " + message.id());
        }

        @Override
        public void detach(MailSession session, MessageRef message) {
            refuseGone(message.id());
            calls.add("detach " + message.mailbox() + " " + message.id());
        }

        @Override
        public void append(MailSession session, String mailbox, byte[] source, Flags flags) {
            calls.add("append " + mailbox);
        }

        @Override
        public void setFlag(
                MailSession session, MessageRef message, Flags.Marker flag, boolean add) {
            calls.add((add ? "add " : "remove ") + flag.wire() + " " + message.id());
        }

        private void refuseGone(String handle) {
            if (gone.contains(handle)) {
                throw new PimalayaException("Requested entity was not found.", 404);
            }
            if (refusing.contains(handle)) {
                throw new PimalayaException("NO [CANNOT] not in this mailbox", null, true);
            }
        }
    }

    @Before
    public void setUp() throws Exception {
        context = RuntimeEnvironment.getApplication();
        pimdir = new PimdirDb(context);
        fixtures = new ItemFixtures(pimdir);
        store = new MailStore(context, pimdir);
        store.replaceMailboxes(
                EMAIL,
                List.of(
                        new Mailbox("INBOX", "inbox"),
                        new Mailbox("Trash", "trash"),
                        new Mailbox("Sent", "sent"),
                        new Mailbox("Archive", "")));
        accountId = new PimdirAccount(context).idOf(EMAIL);
        inbox = store.collectionOf(EMAIL, "INBOX");
        trash = store.collectionOf(EMAIL, "Trash");
        sent = store.collectionOf(EMAIL, "Sent");

        file(inbox, named("42", "Hello"));
        synced(trash);
        synced(sent);
    }

    /** Checkpoints a mailbox, as its first sync would (SYNC §7). */
    private void synced(String collection) throws JSONException {
        write(new JSONObject()
                .put("op", "setCheckpoint")
                .put("collection", collection)
                .put("checkpoint", "cp"));
    }

    /** One named member of a listed page, as a mail connector answers it. */
    private static JSONObject named(String handle, String subject) throws JSONException {
        String date = "2026-10-07T08:00:00Z";
        return new JSONObject()
                .put("handle", handle)
                .put("flags", new JSONArray())
                .put("linkId", handle)
                .put(
                        "summary",
                        PimdirSummary.mail(
                                handle + "@example.org", subject, "", "a@example.org", null,
                                date, 0, false))
                .put("sortKey", PimdirSummary.mailSortKey(date));
    }

    /** Files one listed member as the sync would: bound, agreed, clean. */
    private void file(String collection, JSONObject member) throws JSONException {
        JSONObject placement =
                new JSONObject()
                        .put("collection", collection)
                        .put("handle", member.getString("handle"))
                        .put("linkId", member.getString("linkId"))
                        .put("level", "meta")
                        .put("status", "clean")
                        .put("summary", member.getJSONObject("summary"))
                        .put("sortKey", member.getString("sortKey"))
                        .put("flags", new JSONArray())
                        .put("base", new JSONObject().put("flags", new JSONArray()));
        write(new JSONObject().put("op", "upsert").put("placement", placement));
    }

    private void write(JSONObject... ops) throws JSONException {
        JSONArray writes = new JSONArray();
        for (JSONObject op : ops) {
            writes.put(op);
        }
        String reply =
                stager().serve(new JSONObject().put("op", "write").put("writes", writes).toString());
        assertEquals("{}", reply);
    }

    private MailStager stager() {
        return new MailStager(pimdir, Clients.real());
    }

    private String scalar(String sql, String... args) {
        try (Cursor cursor = pimdir.getReadableDatabase().rawQuery(sql, args)) {
            return cursor.moveToFirst() && !cursor.isNull(0) ? cursor.getString(0) : null;
        }
    }

    private SyncReport sync(Server server, String collection) {
        return new OfflineClient().syncImmutable(server.engine, collection, null, false);
    }

    @Test
    public void aMoveShowsInTheTargetAtOnceAndPending() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        assertEquals("the source is a tombstone", "1",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", inbox));
        assertEquals("the target holds it, live", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", trash));
        assertEquals("with the summary the store holds of it", "Hello",
                scalar("SELECT title FROM summary WHERE item = (SELECT id FROM items WHERE collection = ? AND link_id = '42')",
                        trash));

        List<MailStore.StoredMessage> rows = MailFixtures.merged(store, 10);
        assertEquals(1, rows.size());
        assertEquals("Trash", rows.get(0).mailbox);
    }

    /**
     * A move into a mailbox the roster declares and no pass listed is the
     * server's own (pimdir SYNC §7): the roster registers it as synced by the
     * server (STORAGE §15.6), so its create carries the origin a server move
     * needs, the message's body not held.
     */
    @Test
    public void aBodilessMoveIntoAMailboxNeverListedIsTheServersOwn() throws Exception {
        String archive = store.collectionOf(EMAIL, "Archive");
        stager().mutateMove(inbox, "42", archive);

        assertEquals("the target holds it, live", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'",
                        archive));
        JSONObject source =
                new JSONObject(
                                stager().serve(
                                        new JSONObject()
                                                .put("op", "load")
                                                .put("collection", inbox)
                                                .toString()))
                        .getJSONArray("placements")
                        .getJSONObject(0);
        assertEquals("tombstone", source.getString("status"));
        assertEquals(archive, source.getJSONObject("origin").getString("collection"));
    }

    /**
     * A mailbox gone from the roster stays while it holds the target of a
     * staged move: dropped with it, the source's removal went to the server
     * as a delete, and the message was in no mailbox at all.
     */
    @Test
    public void aMoveIntoAMailboxGoneFromTheRosterDeletesNothing() throws Exception {
        String archive = store.collectionOf(EMAIL, "Archive");
        stager().mutateMove(inbox, "42", archive);

        roster("Trash", "Old");
        assertEquals(List.of("relocate INBOX 42 Archive"), pushed());

        roster("Trash", "Old");
        assertEquals("it leaves once the server took the message", "0",
                scalar("SELECT count(*) FROM collections WHERE id = ?", archive));
    }

    /** The same for a delete, which is a move into the trash. */
    @Test
    public void aDeleteIntoATrashRenamedSinceDeletesNothing() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        roster("Corbeille", "Archive");
        assertEquals(List.of("relocate INBOX 42 Trash"), pushed());
    }

    /** A removed account takes its mailboxes along, whatever they hold. */
    @Test
    public void aForgottenAccountDropsAStagedMove() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        store.forget(EMAIL);
        assertEquals("0", scalar("SELECT count(*) FROM items"));
    }

    /** Reads the roster again, its trash and its last mailbox so named. */
    private void roster(String trash, String last) {
        store.replaceMailboxes(
                EMAIL,
                List.of(
                        new Mailbox("INBOX", "inbox"),
                        new Mailbox(trash, "trash"),
                        new Mailbox("Sent", "sent"),
                        new Mailbox(last, "")));
    }

    /** Syncs the inbox, its message listed: what the server was asked. */
    private List<String> pushed() throws Exception {
        Server server = new Server();
        server.listed.put(named("42", "Hello"));
        sync(server, inbox);
        return server.calls;
    }

    /**
     * A move into a collection no source syncs is refused, staging nothing
     * (pimdir SYNC §7, vector 229): no source could push its create. A
     * mailbox no roster declared, as one a store held before its roster
     * registered it.
     */
    @Test
    public void aMoveIntoAMailboxNoSourceSyncsIsRefused() throws Exception {
        String elsewhere = PimdirAccount.collectionId(accountId, "Elsewhere");
        new PimdirCollections(pimdir, context)
                .ensure(elsewhere, EMAIL, PimdirSummary.MAIL, "Elsewhere");
        try {
            stager().mutateMove(inbox, "42", elsewhere);
            throw new AssertionError("a move no source could push stages");
        } catch (PimalayaException refused) {
            assertTrue(refused.getMessage(), refused.getMessage().contains("no source syncs"));
        }

        assertEquals("the source stays live", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", inbox));
        assertNull("nothing lands in the target",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'",
                        elsewhere));
    }

    /**
     * A delete into a trash the filter leaves unticked, which no pass ever
     * listed, is staged as a move and pushed as the server's relocation
     * (pimdir SYNC §7): the roster registers every mailbox its server
     * declares as synced by it (STORAGE §15.6), and listing the trash stays
     * the filter's choice.
     */
    @Test
    public void aDeleteIntoATrashNeverListedIsStagedAndPushed() throws Exception {
        String email = "joe@example.com";
        store.replaceMailboxes(
                email, List.of(new Mailbox("INBOX", "inbox"), new Mailbox("Trash", "trash")));
        String account = new PimdirAccount(context).idOf(email);
        String joeInbox = store.collectionOf(email, "INBOX");
        String joeTrash = store.collectionOf(email, "Trash");
        file(joeInbox, named("9", "Bye"));
        assertFalse("the trash is unticked",
                MergedFilter.of(context, PimDomain.MAIL).chosen(joeTrash));

        MailStore.StoredMessage row = null;
        for (MailStore.StoredMessage message : MailFixtures.merged(store, 10)) {
            if (message.collection.equals(joeInbox)) {
                row = message;
            }
        }
        assertEquals(MailStager.Deletion.MOVED, stager().stageDelete(row));
        assertEquals("the trash shows it at once", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '9'",
                        joeTrash));

        Server server = new Server(null, account);
        server.listed = new JSONArray().put(named("9", "Bye"));
        sync(server, joeInbox);

        assertEquals(List.of("relocate INBOX 9 Trash"), server.calls);
        assertNull("the trash is still never listed",
                scalar("SELECT checkpoint FROM sources WHERE collection = ?", joeTrash));
    }

    /**
     * A move meeting a conflict is refused (pimdir SYNC §7, vectors 155 and
     * 156): it states no resolution, and its tombstone would leave the
     * conflict standing under a placement no listing shows. The refusal
     * crosses the bridge as any other, nothing staged in either mailbox,
     * which is what a delete into the trash stages too.
     */
    @Test
    public void aMoveOverAConflictIsRefusedAndStagesNothing() throws Exception {
        pimdir.getWritableDatabase()
                .execSQL(
                        "UPDATE bindings SET conflicted = 1, conflict_revision = 'r2'"
                                + " WHERE collection = ? AND handle = '42'",
                        new Object[] {inbox});

        try {
            stager().mutateMove(inbox, "42", trash);
            throw new AssertionError("a move over a conflict staged");
        } catch (PimalayaException refused) {
            assertTrue(refused.getMessage(), refused.getMessage().contains("conflict"));
        }
        MailStore.StoredMessage row = MailFixtures.merged(store, 10).get(0);
        try {
            stager().stageDelete(row);
            throw new AssertionError("a delete into the trash over a conflict staged");
        } catch (PimalayaException refused) {
            assertTrue(refused.getMessage(), refused.getMessage().contains("conflict"));
        }

        assertEquals("the source stays live", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", inbox));
        assertNull("nothing lands in the target",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", trash));
        assertEquals("the conflict stands", "1",
                scalar("SELECT conflicted FROM bindings WHERE collection = ? AND handle = '42'",
                        inbox));
    }

    /**
     * The schema takes a message's date as an instant in UTC at seconds
     * precision alone (pimdir STORAGE §13): a summary stating another shape,
     * an offset here, is written with no date, as io-pimdir stores it, the
     * write never refused.
     */
    @Test
    public void aSummaryDatedInAnotherShapeIsWrittenUndated() throws Exception {
        JSONObject summary =
                PimdirSummary.mail(
                        "m9@example.org", "Offset", "", "a@example.org", null,
                        "2026-10-07T08:00:00Z", 12, false);
        summary.put("date", "2026-10-07T10:00:00+02:00");

        stager().mutateAdd(
                sent,
                "m9@example.org",
                "Subject: Offset\r\n\r\nbody\r\n",
                Flags.none(),
                summary,
                "2026-10-07T08:00:00Z");

        String row =
                "FROM summary WHERE item = (SELECT id FROM items"
                        + " WHERE collection = ? AND link_id = 'm9@example.org')";
        assertEquals("Offset", scalar("SELECT title " + row, sent));
        assertNull("no date of another shape", scalar("SELECT date " + row, sent));
    }

    @Test
    public void theTombstoneOfAMoveNamesItsDestination() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        JSONArray placements =
                new JSONObject(
                                stager().serve(
                                        new JSONObject()
                                                .put("op", "load")
                                                .put("collection", inbox)
                                                .toString()))
                        .getJSONArray("placements");

        JSONObject source = placements.getJSONObject(0);
        assertEquals("tombstone", source.getString("status"));
        assertEquals(trash, source.getJSONObject("origin").getString("collection"));
        assertEquals("under the pending create's handle", PimdirStorage.provisionalOf("42"),
                source.getJSONObject("origin").getString("handle"));
    }

    @Test
    public void aMoveIsPushedAsARelocationAndItsTargetWithdrawn() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        Server server = new Server();
        server.listed = new JSONArray().put(named("42", "Hello"));
        sync(server, inbox);

        assertEquals(List.of("relocate INBOX 42 Trash"), server.calls);
        assertNull("the target's create is withdrawn, the arrival brings it",
                scalar("SELECT link_id FROM items WHERE collection = ?", trash));
        assertTrue(MailFixtures.merged(store, 10).isEmpty());
    }

    /**
     * A move whose server states the UID the message took in the target
     * ({@code COPYUID}, pimdir SYNC §4) lands the target's create on it in
     * the push's own write: bound there at once, never withdrawn for a later
     * listing to bring, which could land it on another message stating the
     * same Message-ID.
     */
    @Test
    public void aMoveStatingItsCopyUidLandsTheTargetCreateOnIt() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        Server server = new Server();
        server.listed = new JSONArray().put(named("42", "Hello"));
        server.copyUids.put("42", "812");
        sync(server, inbox);

        assertEquals(List.of("relocate INBOX 42 Trash"), server.calls);
        assertEquals(
                "the target's create bound under the stated UID",
                "812",
                scalar("SELECT b.handle FROM bindings b JOIN items i ON i.id = b.item"
                        + " WHERE i.collection = ?", trash));
        assertEquals("and live", "0",
                scalar("SELECT deleted FROM items WHERE collection = ?", trash));
    }

    @Test
    public void aCopyKeepsItsSourceAndIsPushedAsAServerCopy() throws Exception {
        stager().mutateCopy(inbox, "42", sent);

        assertEquals("the source stays", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", inbox));
        assertEquals("the target holds it, live", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", sent));
        assertEquals(2, MailFixtures.merged(store, 10).size());

        Server server = new Server();
        sync(server, sent);

        assertEquals("no body uploaded", List.of("copy INBOX 42 Sent"), server.calls);
    }

    /** A copy comes from its own mailbox, whatever other reuses its UID. */
    @Test
    public void aCopyComesFromItsOwnMailboxWhereAnotherReusesItsUid() throws Exception {
        String archive = store.collectionOf(EMAIL, "Archive");
        file(archive, named("42", "Other").put("summary", PimdirSummary.mail(
                "other@example.org", "Other", "", "a@example.org", null,
                "2026-10-07T08:00:00Z", 0, false)));
        synced(archive);
        stager().mutateCopy(archive, "42", sent);

        Server server = new Server();
        sync(server, sent);

        assertEquals(List.of("copy Archive 42 Sent"), server.calls);
    }

    @Test
    public void aMoveTargetWaitsForItsSource() throws Exception {
        fixtures.putObject(inbox, "42", "Subject: Hello\r\n\r\nbody\r\n".getBytes(StandardCharsets.UTF_8));
        stager().mutateMove(inbox, "42", trash);

        Server server = new Server();
        SyncReport report = sync(server, trash);

        assertTrue("derived and rejected: " + report, report.rejected() == 1);
        assertTrue("no copy, no append: the source's removal delivers it", server.calls.isEmpty());
        assertEquals("still pending", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '42'", trash));
    }

    @Test
    public void aRemovalInTheTrashIsADeleteForGood() throws Exception {
        file(trash, named("7", "Old"));
        stager().mutateRemove(trash, "7");

        Server server = new Server();
        server.listed = new JSONArray().put(named("7", "Old"));
        sync(server, trash);

        assertEquals(List.of("destroy Trash 7"), server.calls);
    }

    /** The first listed row of one mailbox, null when it lists none. */
    private MailStore.StoredMessage rowIn(String mailbox) {
        for (MailStore.StoredMessage row : MailFixtures.merged(store, 10)) {
            if (row.mailbox.equals(mailbox)) {
                return row;
            }
        }
        return null;
    }

    @Test
    public void aTrashDeleteOnAServerErasingNoSingleMessageMarksIt() throws Exception {
        file(trash, named("7", "Old"));
        MailPolicy.markExpungesOne(context, accountId, false);

        assertEquals(MailStager.Deletion.MARKED, stager().stageDelete(rowIn("Trash")));

        // NOTE: no UIDPLUS: an EXPUNGE would take every marked message, so the
        // row stays, saying so, rather than leaving and coming back.
        MailStore.StoredMessage row = rowIn("Trash");
        assertTrue(row.deleted());
        assertEquals("not a tombstone", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '7'", trash));
    }

    @Test
    public void aTrashDeleteOnAServerErasingOneMessageRemovesIt() throws Exception {
        file(trash, named("7", "Old"));
        MailPolicy.markExpungesOne(context, accountId, true);

        assertEquals(MailStager.Deletion.ERASED, stager().stageDelete(rowIn("Trash")));
        assertNull(rowIn("Trash"));
    }

    @Test
    public void aSentCopyIsHiddenWhileItsSubmissionWaits() throws Exception {
        String date = "2026-10-08T09:00:00Z";
        String body = "Message-ID: <m2@example.com>\r\nFrom: " + EMAIL + "\r\n"
                + "To: bob@example.org\r\nSubject: Hi\r\n\r\nbody\r\n";
        store.outbox().queueSubmission(EMAIL, body.getBytes(StandardCharsets.UTF_8));
        stager().mutateAdd(
                sent,
                "m2@example.com",
                body,
                Flags.of(Flags.Marker.SEEN),
                PimdirSummary.mail("m2@example.com", "Hi", null, EMAIL, "bob@example.org",
                        date, body.length(), false),
                PimdirSummary.mailSortKey(date));

        MailStore.Query everything = store.query((account, mailbox) -> true, false, false, "");
        assertNull("the outbox row stands for it", rowIn("Sent"));
        assertEquals("the inbox's message alone", 1, store.count(everything));
        assertEquals("a whole page past the hidden newer row", "INBOX",
                store.page(everything, null, 0, 1).get(0).mailbox);
        assertEquals("Sent alone, no outbox row stands for it", 1,
                store.count(store.query(
                        (account, collection) ->
                                collection.equals(store.collectionOf(EMAIL, "Sent")),
                        false,
                        false,
                        "")));

        store.outbox().acknowledge(store.outbox().outgoing().get(0).queued.id());

        assertNotNull("shown once the submission went", rowIn("Sent"));
        assertEquals(2, store.count(store.query((account, mailbox) -> true, false, false, "")));
    }

    @Test
    public void aDeleteOfAMessageGoneIsAcceptedAndThePageStillLands() throws Exception {
        file(trash, named("7", "Old"));
        stager().mutateRemove(trash, "7");

        Server server = new Server();
        server.gone.add("7");
        server.listed = new JSONArray().put(named("7", "Old")).put(named("8", "New"));
        SyncReport report = sync(server, trash);

        assertFalse("no failure: " + report, String.valueOf(report).contains("error"));
        assertTrue("accepted: " + report, report.pushed() == 1);
        assertEquals("the page landed", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '8'", trash));
        assertNull("the removal converged",
                scalar("SELECT handle FROM bindings WHERE item = (SELECT id FROM items WHERE collection = ? AND link_id = '7')",
                        trash));
    }

    /**
     * A delete the server refuses as it stands is answered refused: the
     * refusal is recorded on the binding and reported, and the next sync
     * holds the same change rather than pushing it again (pimdir SYNC §4,
     * §5).
     */
    @Test
    public void aDeleteRefusedAsItStandsIsHeldAndReported() throws Exception {
        file(trash, named("7", "Old"));
        stager().mutateRemove(trash, "7");

        Server server = new Server();
        server.refusing.add("7");
        server.listed = new JSONArray().put(named("7", "Old")).put(named("8", "New"));
        SyncReport report = sync(server, trash);

        assertEquals("nothing accepted: " + report, 0, report.pushed());
        assertEquals(1, report.refusals().size());
        assertEquals("7", report.refusals().get(0).handle());
        assertTrue(report.refusals().get(0).reason().contains("CANNOT"));
        assertEquals("the page landed", "0",
                scalar("SELECT deleted FROM items WHERE collection = ? AND link_id = '8'", trash));
        assertNotNull("recorded on the binding",
                scalar("SELECT refusal FROM bindings WHERE handle = '7' AND collection = ?",
                        trash));

        server.calls.clear();
        report = sync(server, trash);
        assertTrue("held: " + server.calls, server.calls.isEmpty());
        assertEquals("reported again", 1, report.refusals().size());
    }

    @Test
    public void aMoveOfAMessageGoneIsAcceptedAndItsTargetWithdrawn() throws Exception {
        stager().mutateMove(inbox, "42", trash);

        Server server = new Server();
        server.gone.add("42");
        server.listed = new JSONArray().put(named("42", "Hello"));
        SyncReport report = sync(server, inbox);

        assertTrue("accepted: " + report, report.pushed() == 1);
        assertNull("nothing moves into the target",
                scalar("SELECT link_id FROM items WHERE collection = ?", trash));
    }

    /** A round's only page, closed on {@code checkpoint}. */
    private static JSONObject round(JSONArray items, String checkpoint) throws JSONException {
        return new JSONObject()
                .put("items", items)
                .put("vanished", new JSONArray())
                .put("complete", true)
                .put("last", true)
                .put("checkpoint", checkpoint);
    }

    /** A delta page: what the history since the checkpoint names, and went. */
    private static JSONObject delta(JSONArray items, String checkpoint, String... vanished)
            throws JSONException {
        return new JSONObject()
                .put("items", items)
                .put("vanished", new JSONArray(List.of(vanished)))
                .put("complete", false)
                .put("last", true)
                .put("checkpoint", checkpoint);
    }

    /** The body of message 42, stored by opening it. */
    private static final String OPENED =
            "Message-ID: <42@example.org>\r\nFrom: a@example.org\r\nSubject: Hello\r\n\r\nbody\r\n";

    /**
     * A Gmail inbox message opened, then deleted: its server, on a session.
     *
     * <p>Both mailboxes closed a round first, so every pass after lists a
     * delta; the body stored and read staged, as the reader leaves them.
     */
    private Server openedThenDeletedOnGmail() throws Exception {
        MailPolicy.markAccountWide(context, accountId, true);
        Server server =
                new Server(MailWire.session(new Account("google://jane@gmail.com", "", "t", null)));
        server.pages.put("INBOX", round(new JSONArray().put(named("42", "Hello")), "h0"));
        server.pages.put("Trash", round(new JSONArray(), "h0"));
        pass(server);

        // NOTE: filed as a fetch lands it, its base moved to it, else the
        // body reads as a local edit the move would wait on.
        String hash = PimdirHash.of(OPENED);
        JSONObject member = named("42", "Hello");
        write(
                new JSONObject().put("op", "storeObject").put("hash", hash).put("body", OPENED),
                new JSONObject()
                        .put("op", "upsert")
                        .put("placement", new JSONObject()
                                .put("collection", inbox)
                                .put("handle", "42")
                                .put("linkId", "42")
                                .put("level", "full")
                                .put("status", "clean")
                                .put("object", hash)
                                .put("summary", member.getJSONObject("summary"))
                                .put("sortKey", member.getString("sortKey"))
                                .put("flags", new JSONArray())
                                .put("base", new JSONObject()
                                        .put("flags", new JSONArray())
                                        .put("object", hash))));
        stager().mutateFlags(inbox, "42", Flags.of(Flags.Marker.SEEN));
        stager().mutateMove(inbox, "42", trash);
        return server;
    }

    /** A pass over the inbox, then the trash, as a Gmail pass orders them. */
    private void pass(Server server) {
        sync(server, inbox);
        sync(server, trash);
    }

    /**
     * An ordinary Gmail delete whose trash listing predates the move: its
     * create waits with nothing staged on it, which tells nobody anything.
     */
    @Test
    public void anOrdinaryGmailDeleteTellsNothingWaiting() throws Exception {
        Server server = openedThenDeletedOnGmail();
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        server.pages.put("Trash", delta(new JSONArray(), "h1"));
        pass(server);

        assertEquals("nothing the user did waits", List.of(), pimdir.heldActions().untold());
    }

    /** A delete for good held on the trash row is told once, a restart too. */
    @Test
    public void aDeleteForGoodHeldOnTheTrashIsToldOnceAcrossARestart() throws Exception {
        Server server = deletedNotLandedOnGmail();
        assertEquals("an ordinary delete", List.of(), pimdir.heldActions().untold());

        stager().stageDelete(rowIn("Trash"));
        assertEquals(List.of(new HeldActions.Held(trash, 1)), pimdir.heldActions().untold());
        assertEquals("told once", List.of(), pimdir.heldActions().untold());
        assertEquals("a restart tells it no second time",
                List.of(), new PimdirDb(context).heldActions().untold());

        passAfterTheTrash(server);
        assertTrue("pushed: " + server.calls, server.calls.contains("destroy Trash 42"));
        assertEquals("nothing held any more", List.of(), pimdir.heldActions().untold());
    }

    /** A Gmail delete stays in the trash whole through the pass pushing it. */
    @Test
    public void aGmailDeleteStaysInTheTrashThroughThePassPushingIt() throws Exception {
        Server server = openedThenDeletedOnGmail();

        // NOTE: a Gmail pass replays the account's history once, read by
        // the inbox's listing before its push: no delta names the move.
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        server.pages.put("Trash", delta(new JSONArray(), "h1"));
        pass(server);

        assertEquals("the trash pushed nothing of it", List.of("relocate INBOX 42 Trash"),
                server.calls);
        assertNotNull("still in the trash", rowIn("Trash"));
        assertEquals("with its body", PimdirHash.of(OPENED),
                scalar("SELECT (SELECT o.hash FROM objects o WHERE o.id = items.object) FROM items WHERE collection = ? AND link_id = '42'",
                        trash));
    }

    /** The next pass's arrival lands the delete, its body kept. */
    @Test
    public void aGmailDeleteLandsOnItsArrivalWhole() throws Exception {
        Server server = openedThenDeletedOnGmail();
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        server.pages.put("Trash", delta(new JSONArray(), "h1"));
        pass(server);

        server.pages.put("INBOX", delta(new JSONArray(), "h2", "42"));
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h2"));
        pass(server);

        assertEquals("one message in the trash", "1",
                scalar("SELECT count(*) FROM items WHERE collection = ?", trash));
        assertEquals("bound to the message", "42",
                scalar("SELECT handle FROM bindings WHERE item = (SELECT id FROM items WHERE collection = ? AND link_id = '42')",
                        trash));
        assertEquals("with its body", PimdirHash.of(OPENED),
                scalar("SELECT (SELECT o.hash FROM objects o WHERE o.id = items.object) FROM items WHERE collection = ? AND link_id = '42'",
                        trash));
        assertEquals("relocate INBOX 42 Trash", server.calls.get(0));
        for (String call : server.calls) {
            assertFalse("never copied nor appended: " + call,
                    call.startsWith("copy") || call.startsWith("append"));
        }
    }

    /**
     * A Gmail delete the trash's listing landed before the inbox pushed the
     * move: the inbox's removal never destroys what the trash holds.
     */
    @Test
    public void aGmailDeleteLandedInTheTrashFirstIsNeverDestroyed() throws Exception {
        Server server = openedThenDeletedOnGmail();
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h1"));
        sync(server, trash);
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        sync(server, inbox);

        assertFalse("destroyed: " + server.calls, server.calls.contains("destroy INBOX 42"));
        assertTrue("left the inbox: " + server.calls, server.calls.contains("detach INBOX 42"));
        assertNotNull("still in the trash", rowIn("Trash"));
    }

    /** A Gmail delete for good from the trash, held nowhere else, destroys. */
    @Test
    public void aGmailDeleteForGoodFromTheTrashDestroys() throws Exception {
        MailPolicy.markAccountWide(context, accountId, true);
        file(trash, named("7", "Old"));
        stager().mutateRemove(trash, "7");

        Server server = new Server();
        server.listed = new JSONArray().put(named("7", "Old"));
        sync(server, trash);

        assertEquals(List.of("destroy Trash 7"), server.calls);
    }

    /**
     * A Gmail delete for good from the trash beside another message sharing
     * its Message-ID in the inbox: that one is not this message, which goes.
     */
    @Test
    public void aGmailDeleteForGoodBesideAnotherMessageOfItsIdDestroys() throws Exception {
        MailPolicy.markAccountWide(context, accountId, true);
        file(inbox, named("8", "Other").put("linkId", "m@example.org"));
        file(trash, named("7", "Old").put("linkId", "m@example.org"));
        stager().mutateRemove(trash, "7");

        Server server = new Server();
        server.listed = new JSONArray().put(named("7", "Old").put("linkId", "m@example.org"));
        sync(server, trash);

        assertEquals(List.of("destroy Trash 7"), server.calls);
    }

    /**
     * A Gmail removal from one mailbox of a message another holds under
     * another key: one id is one message, which only leaves that mailbox.
     */
    @Test
    public void aGmailRemovalOfAMessageHeldElsewhereUnderAnotherKeyLeaves() throws Exception {
        MailPolicy.markAccountWide(context, accountId, true);
        String archive = store.collectionOf(EMAIL, "Archive");
        file(inbox, named("7", "Old").put("linkId", "dup:m@example.org#7"));
        file(archive, named("7", "Old").put("linkId", "m@example.org"));
        synced(archive);
        stager().mutateRemove(archive, "7");

        Server server = new Server();
        server.listed = new JSONArray().put(named("7", "Old").put("linkId", "m@example.org"));
        sync(server, archive);

        assertEquals(List.of("detach Archive 7"), server.calls);
    }

    /** The read marker staged before a Gmail delete reaches the server. */
    @Test
    public void aGmailDeleteOfAnOpenedMessageLandsRead() throws Exception {
        Server server = openedThenDeletedOnGmail();
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        server.pages.put("Trash", delta(new JSONArray(), "h1"));
        pass(server);
        server.pages.put("INBOX", delta(new JSONArray(), "h2", "42"));
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h2"));
        pass(server);

        assertTrue("pushed: " + server.calls,
                server.calls.contains("add " + Flags.Marker.SEEN.wire() + " 42"));
        assertEquals("read", "1", scalar("SELECT marks & 1 FROM items WHERE collection = ?", trash));
    }

    /**
     * A move's target listed before its source pushed it (moved on another
     * client too) keeps the read marker staged before the move.
     */
    @Test
    public void aMoveTargetListedBeforeItsPushKeepsItsMarkers() throws Exception {
        Server server = openedThenDeletedOnGmail();
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h1"));
        sync(server, trash);

        assertTrue("pushed: " + server.calls,
                server.calls.contains("add " + Flags.Marker.SEEN.wire() + " 42"));
        assertEquals("read", "1", scalar("SELECT marks & 1 FROM items WHERE collection = ?", trash));
    }

    /**
     * A Gmail delete pushed by a pass not listing the trash, the inbox's
     * alone (a pull under the Inbox chip, or the trash unticked): the trash's
     * row is its pending create, not landed yet.
     */
    private Server deletedNotLandedOnGmail() throws Exception {
        Server server = openedThenDeletedOnGmail();
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        sync(server, inbox);
        assertEquals(List.of("relocate INBOX 42 Trash"), server.calls);
        assertNotNull(rowIn("Trash"));
        return server;
    }

    /** The next pass: the history names the message trashed since. */
    private void passAfterTheTrash(Server server) throws Exception {
        server.pages.put("INBOX", delta(new JSONArray(), "h2", "42"));
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h2"));
        pass(server);
    }

    /** Deleting it for good from the trash before it lands is pushed. */
    @Test
    public void aGmailDeleteForGoodBeforeTheTrashLandsItIsPushed() throws Exception {
        Server server = deletedNotLandedOnGmail();

        assertEquals(MailStager.Deletion.ERASED, stager().stageDelete(rowIn("Trash")));
        assertNull("gone from the trash at once", rowIn("Trash"));
        passAfterTheTrash(server);

        assertTrue("deleted on the server: " + server.calls,
                server.calls.contains("destroy Trash 42"));
        assertNull("not back in the trash", rowIn("Trash"));
    }

    /** Restoring it from the trash before it lands is pushed. */
    @Test
    public void aGmailRestoreBeforeTheTrashLandsItIsPushed() throws Exception {
        Server server = deletedNotLandedOnGmail();

        stager().stageMove(rowIn("Trash"), inbox);
        assertNotNull("back in the inbox at once", rowIn("INBOX"));
        passAfterTheTrash(server);

        assertTrue("restored on the server: " + server.calls,
                server.calls.contains("relocate Trash 42 INBOX"));
        assertNull("not back in the trash", rowIn("Trash"));
    }

    /**
     * A restore held on the trash row whose target another client restored
     * first: the trash's removal leaves the trash, never destroying it.
     */
    @Test
    public void aGmailRestoreWhoseTargetLandedFirstIsNeverDestroyed() throws Exception {
        Server server = deletedNotLandedOnGmail();
        stager().stageMove(rowIn("Trash"), inbox);
        server.pages.put("INBOX", delta(new JSONArray().put(named("42", "Hello")), "h2"));
        sync(server, inbox);
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h2"));
        sync(server, trash);

        assertFalse("destroyed: " + server.calls, server.calls.contains("destroy Trash 42"));
        assertTrue("left the trash: " + server.calls, server.calls.contains("detach Trash 42"));
        assertNotNull("in the inbox", rowIn("INBOX"));
    }

    /** A delete for good staged while the move into the trash is in flight. */
    @Test
    public void aGmailDeleteForGoodDuringTheRelocationIsPushed() throws Exception {
        openedThenDeletedOnGmail();
        boolean[] staged = {false};
        Server server =
                new Server(MailWire.session(new Account("google://jane@gmail.com", "", "t", null))) {
                    @Override
                    public String relocate(MailSession session, MessageRef message, String target) {
                        String moved = super.relocate(session, message, target);
                        if (staged[0]) {
                            return moved;
                        }
                        staged[0] = true;
                        try {
                            assertEquals(MailStager.Deletion.ERASED,
                                    stager().stageDelete(rowIn("Trash")));
                        } catch (JSONException failure) {
                            throw new AssertionError(failure);
                        }
                        return moved;
                    }
                };
        server.pages.put("INBOX", delta(new JSONArray(), "h1"));
        sync(server, inbox);
        assertNull("gone from the trash at once", rowIn("Trash"));

        server.pages.put("INBOX", delta(new JSONArray(), "h2", "42"));
        server.pages.put("Trash", delta(new JSONArray().put(named("42", "Hello")), "h2"));
        sync(server, inbox);
        sync(server, trash);

        assertTrue("deleted on the server: " + server.calls,
                server.calls.contains("destroy Trash 42"));
        assertNull("not back in the trash", rowIn("Trash"));
    }

    @Test
    public void aSentCopyLandsOnTheArrivalCarryingItsMessageId() throws Exception {
        String date = "2026-10-08T09:00:00Z";
        String body = "Message-ID: <m1@example.com>\r\nSubject: Hi\r\n\r\nbody\r\n";
        stager().mutateAdd(
                sent,
                "m1@example.com",
                body,
                Flags.of(Flags.Marker.SEEN),
                PimdirSummary.mail("m1@example.com", "Hi", null, EMAIL, "bob@example.org",
                        date, body.length(), false),
                PimdirSummary.mailSortKey(date));

        JSONObject arrival =
                new JSONObject()
                        .put("handle", "900")
                        .put("flags", new JSONArray().put(Flags.Marker.SEEN.wire()))
                        .put("linkId", "m1@example.com")
                        .put(
                                "summary",
                                PimdirSummary.mail("m1@example.com", "Hi", null, EMAIL,
                                        "bob@example.org", date, body.length(), false))
                        .put("sortKey", PimdirSummary.mailSortKey(date));
        Server server = new Server();
        server.listed = new JSONArray().put(arrival);
        sync(server, sent);

        assertTrue("landed, not appended", server.calls.isEmpty());
        assertEquals("filed under the create's key", "m1@example.com",
                scalar("SELECT link_id FROM items WHERE collection = ?", sent));
        assertEquals("1", scalar("SELECT count(*) FROM items WHERE collection = ?", sent));
        assertEquals("Hi",
                scalar("SELECT title FROM summary WHERE item IN (SELECT id FROM items WHERE collection = ?)", sent));
    }

    /** A self-send Gmail delivers unread stays unread, nothing pushed. */
    @Test
    public void aSentCopyTakesTheFlagsOfTheProvidersOwnCopy() throws Exception {
        String date = "2026-10-08T09:00:00Z";
        String body = "Message-ID: <m1@example.com>\r\nSubject: Hi\r\n\r\nbody\r\n";
        stager().mutateAdd(
                sent,
                "m1@example.com",
                body,
                Flags.of(Flags.Marker.SEEN),
                PimdirSummary.mail("m1@example.com", "Hi", null, EMAIL, EMAIL,
                        date, body.length(), false),
                PimdirSummary.mailSortKey(date));

        JSONObject arrival =
                new JSONObject()
                        .put("handle", "900")
                        .put("flags", new JSONArray())
                        .put("linkId", "m1@example.com")
                        .put(
                                "summary",
                                PimdirSummary.mail("m1@example.com", "Hi", null, EMAIL,
                                        EMAIL, date, body.length(), false))
                        .put("sortKey", PimdirSummary.mailSortKey(date));
        Server server = new Server();
        server.listed = new JSONArray().put(arrival);
        sync(server, sent);
        sync(server, sent);

        assertEquals("nothing pushed", List.of(), server.calls);
        assertEquals("unread, as the provider has it", "0",
                scalar("SELECT marks & 1 FROM items WHERE collection = ?", sent));
    }

    @Test
    public void aCalendarRefusesARelocation() throws Exception {
        String calendar = PimdirAccount.collectionId(accountId, "https://dav.example.org/cal/");
        CalendarEngine engine =
                new CalendarEngine(
                        pimdir, Clients.real(), new RemoteAccount(null, null, accountId));
        JSONObject change =
                new JSONObject()
                        .put("op", "remove")
                        .put("key", "k")
                        .put("handle", "a.ics")
                        .put("to", "elsewhere")
                        .put("linkId", "a.ics");
        JSONObject reply =
                new JSONObject(
                        engine.serve(
                                new JSONObject()
                                        .put("op", "push")
                                        .put("collection", calendar)
                                        .put("changes", new JSONArray().put(change))
                                        .toString()));

        JSONObject result = reply.getJSONArray("results").getJSONObject(0);
        assertFalse("refused rather than deleted", result.getBoolean("accepted"));
    }
}
