package org.pimalaya.mail;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNull;

import android.content.Context;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;
import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.pimalaya.account.MergedFilter;
import org.pimalaya.account.PimDomain;
import org.pimalaya.client.AccountClient;
import org.pimalaya.client.CalendarClient;
import org.pimalaya.client.Clients;
import org.pimalaya.client.ContactClient;
import org.pimalaya.client.FloorReply;
import org.pimalaya.client.MailClient;
import org.pimalaya.client.MailPage;
import org.pimalaya.client.MailRequest;
import org.pimalaya.client.MailSession;
import org.pimalaya.client.MailWire;
import org.pimalaya.client.Mailbox;
import org.pimalaya.client.OfflineClient;
import org.pimalaya.pimdir.PimdirAccount;
import org.pimalaya.pimdir.PimdirDb;
import org.pimalaya.pimdir.PimdirSummary;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;

import java.time.Instant;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;

/**
 * The background fill's listing queue.
 *
 * <p>Which mailbox a free job lists next, that one under way is never taken
 * twice, and that the queue stops when it may not run and resumes from the
 * floors it reached: over the app's store, each chunk widened by the real
 * engine against a fake bridge client.
 */
@RunWith(RobolectricTestRunner.class)
public class MailFillTest {
    private static final String EMAIL = "jane@example.com";
    private static final Instant TOP = Instant.parse("2026-10-01T00:00:00Z");

    private Context context;
    private PimdirDb pimdir;
    private MailStore store;

    @Before
    public void setUp() {
        context = RuntimeEnvironment.getApplication();
        pimdir = new PimdirDb(context);
        store = new MailStore(context, pimdir);
    }

    private static MailStore.Edge edge(String name, String role, boolean listed, String limit) {
        return new MailStore.Edge("jane@example.com", name, name, role, listed, limit, false);
    }

    /**
     * A server of dated mailboxes, newest on top: each of {@code size}
     * messages, UIDs 1 to {@code size}, each {@code spacing} hours older than
     * the one above it; a mailbox named failing fails every request.
     */
    private final class Server extends MailClient {
        final Map<String, Integer> sizes = new HashMap<>();
        final Map<String, Integer> spacings = new HashMap<>();
        String failing;

        /** The account's driver, on this server. */
        final MailEngine engine =
                new MailEngine(
                        pimdir,
                        new Clients(
                                new AccountClient(), new ContactClient(),
                                new CalendarClient(), this, new OfflineClient()),
                        null,
                        new PimdirAccount(context).idOf(EMAIL));

        /**
         * Files the mailboxes in the store, each ticked in the filter (a first
         * roster ticks the inbox alone) and listed a first time.
         */
        Server(Object... mailboxes) {
            List<Mailbox> boxes = new ArrayList<>();
            for (int at = 0; at < mailboxes.length; at += 4) {
                String name = (String) mailboxes[at];
                boxes.add(new Mailbox(name, (String) mailboxes[at + 1]));
                sizes.put(name, (Integer) mailboxes[at + 2]);
                spacings.put(name, (Integer) mailboxes[at + 3]);
            }
            store.replaceMailboxes(EMAIL, boxes);
            MergedFilter filter = MergedFilter.of(context, PimDomain.MAIL);
            for (Mailbox box : boxes) {
                String collection = store.collectionOf(EMAIL, box.name());
                if (!filter.chosen(collection)) {
                    filter.toggleCollection(collection);
                }
                engine.sync(collection);
            }
        }

        String dateOf(String mailbox, int uid) {
            long hours = (long) (sizes.get(mailbox) - uid) * spacings.get(mailbox);
            return TOP.minusSeconds(hours * 3600).toString();
        }

        private void refuse(String mailbox) {
            if (mailbox.equals(failing)) {
                throw new IllegalStateException(mailbox + " is down");
            }
        }

        @Override
        public FloorReply floor(MailSession session, String mailbox, String before, int count) {
            refuse(mailbox);
            List<String> dates = new ArrayList<>();
            for (int uid = sizes.get(mailbox); uid >= 1 && dates.size() < count; uid--) {
                String date = dateOf(mailbox, uid);
                if (before == null || date.compareTo(before) < 0) {
                    dates.add(date);
                }
            }
            String floor = dates.size() < count ? null : dates.get(dates.size() - 1);
            return new FloorReply(floor, dates.size(), dates);
        }

        @Override
        public MailPage enumerateMailbox(MailSession session, String mailbox, MailRequest request) {
            refuse(mailbox);
            try {
                MailRequest.Listing listing = request.listing();
                String since = request.scope().since();
                String until = request.scope().until();
                JSONObject page =
                        new JSONObject().put("vanished", new JSONArray()).put("last", true);
                if (!listing.round()) {
                    return MailWire.page(page.put("items", new JSONArray()).put("complete", false)
                            .put("checkpoint", "cp"));
                }
                JSONArray items = new JSONArray();
                for (int uid = sizes.get(mailbox); uid >= 1; uid--) {
                    String date = dateOf(mailbox, uid);
                    if ((since == null || date.compareTo(since) >= 0)
                            && (until == null || date.compareTo(until) < 0)) {
                        items.put(named(String.valueOf(uid), date));
                    }
                }
                page.put("items", items).put("complete", true);
                if (!listing.band()) {
                    page.put("checkpoint", "cp");
                }
                return MailWire.page(page);
            } catch (JSONException failure) {
                throw new AssertionError(failure);
            }
        }
    }

    private static JSONObject named(String handle, String date) throws JSONException {
        return new JSONObject()
                .put("handle", handle)
                .put("flags", new JSONArray())
                .put("linkId", handle)
                .put(
                        "summary",
                        PimdirSummary.mail(
                                null, "Subject " + handle, "", "a@example.org", null, date, 0,
                                false))
                .put("sortKey", PimdirSummary.mailSortKey(date));
    }

    /** One fill job's chunk, as the listing pool runs it: whether it landed. */
    private static boolean widen(Server server, MailStore.Edge edge, List<String> widened) {
        try {
            server.engine.widen(edge.collection, MailEngine.FILL_CHUNK);
        } catch (RuntimeException failure) {
            return false;
        }
        widened.add(edge.mailbox);
        return true;
    }

    /** One job taking from the queue until it has nothing for it. */
    private static MailFill.Step drain(
            Server server, MailFill.Queue queue, List<String> widened) {
        MailStore.Edge edge;
        while ((edge = queue.take(true)) != null) {
            queue.done(edge.collection, widen(server, edge, widened));
        }
        return queue.outcome(true);
    }

    @Test
    public void everyFirstChunkComesFirstThenTheInboxAndTheSentMailThenTheMostRecentFloor() {
        List<MailStore.Edge> edges =
                List.of(
                        edge("Projets", "", true, "2026-09-20T00:00:00Z"),
                        edge("Sent", "sent", true, "2026-09-05T00:00:00Z"),
                        edge("INBOX", "inbox", true, "2026-09-08T00:00:00Z"),
                        edge("Archive", "", false, null));
        assertEquals(
                "a mailbox never listed before any fill chunk, the inbox's included",
                "Archive",
                MailFill.next(edges).mailbox);

        List<MailStore.Edge> fresh =
                List.of(
                        edge("Archive", "", false, null),
                        edge("Sent", "sent", false, null),
                        edge("INBOX", "inbox", false, null));
        assertEquals("INBOX", MailFill.next(fresh).mailbox);

        List<MailStore.Edge> listed =
                List.of(
                        edge("Projets", "", true, "2026-09-20T00:00:00Z"),
                        edge("Sent", "sent", true, "2026-09-05T00:00:00Z"),
                        edge("INBOX", "inbox", true, "2026-09-08T00:00:00Z"));
        assertEquals("INBOX", MailFill.next(listed).mailbox);

        assertNull(
                MailFill.next(
                        List.of(edge("INBOX", "inbox", true, null), edge("Sent", "sent", true, null))));
    }

    @Test
    public void aMailboxUnderWayIsNotTakenTwice() {
        Server server = new Server("INBOX", "inbox", 1000, 1, "Projets", "", 1000, 2);
        List<String> widened = new ArrayList<>();
        MailFill.Queue queue = new MailFill.Queue(context, store, EMAIL);

        MailStore.Edge slow = queue.take(true);
        MailStore.Edge other = queue.take(true);
        assertEquals("INBOX", slow.mailbox);
        assertNotEquals(slow.mailbox, other.mailbox);
        assertNull("nothing left for a third job", queue.take(true));

        // NOTE: the other job lands first and takes again while the inbox's
        // chunk is under way: the queue answers what is left, never the inbox.
        queue.done(other.collection, widen(server, other, widened));
        assertEquals("Projets", queue.take(true).mailbox);
    }

    @Test
    public void theFillStopsWhenItMayNotRunAndResumesFromItsFloors() {
        Server server =
                new Server(
                        "INBOX", "inbox", 1000, 1, "Projets", "", 1000, 1, "Sent", "sent", 300, 2);
        List<String> widened = new ArrayList<>();

        MailFill.Queue queue = new MailFill.Queue(context, store, EMAIL);
        MailStore.Edge first = queue.take(true);
        queue.done(first.collection, widen(server, first, widened));
        assertEquals(List.of("INBOX"), widened);

        // NOTE: backgrounded, or the network turned metered: nothing widens.
        assertNull(queue.take(false));
        assertEquals(MailFill.Step.PAUSED, queue.outcome(false));
        assertEquals(List.of("INBOX"), widened);

        assertEquals(
                MailFill.Step.DONE,
                drain(server, new MailFill.Queue(context, store, EMAIL), widened));
        assertEquals(
                "resumed where it stopped, the inbox and the sent mail whole first, each "
                        + "by its most recent floor",
                List.of("INBOX", "Sent", "INBOX", "Projets", "Projets"),
                widened);
    }

    @Test
    public void aMailboxTheFilterUnticksIsNotFilled() {
        Server server = new Server("INBOX", "inbox", 500, 1, "Projets", "", 500, 1);
        List<String> widened = new ArrayList<>();
        MergedFilter.of(context, PimDomain.MAIL)
                .toggleCollection(store.collectionOf(EMAIL, "Projets"));

        assertEquals(
                MailFill.Step.DONE,
                drain(server, new MailFill.Queue(context, store, EMAIL), widened));
        assertEquals(List.of("INBOX"), widened);
    }

    @Test
    public void aFailedChunkStopsTheFill() {
        Server server = new Server("INBOX", "inbox", 1000, 1, "Projets", "", 1000, 1);
        List<String> widened = new ArrayList<>();
        server.failing = "INBOX";

        MailFill.Queue queue = new MailFill.Queue(context, store, EMAIL);
        assertEquals(MailFill.Step.FAILED, drain(server, queue, widened));
        assertEquals("nothing taken after the failure", List.of(), widened);

        server.failing = null;
        assertEquals(
                "and the next start picks it up",
                MailFill.Step.DONE,
                drain(server, new MailFill.Queue(context, store, EMAIL), widened));
    }
}
