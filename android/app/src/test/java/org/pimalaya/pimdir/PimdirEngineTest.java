package org.pimalaya.pimdir;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;

import android.content.Context;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.pimalaya.account.PimDomain;
import org.pimalaya.calendar.CalendarEngine;
import org.pimalaya.calendar.EventStore;
import org.pimalaya.calendar.RemoteAccount;
import org.pimalaya.client.Account;
import org.pimalaya.client.AccountClient;
import org.pimalaya.client.Calendar;
import org.pimalaya.client.CalendarClient;
import org.pimalaya.client.Clients;
import org.pimalaya.client.ContactClient;
import org.pimalaya.client.Event;
import org.pimalaya.client.EventDelta;
import org.pimalaya.client.EventRef;
import org.pimalaya.client.MailClient;
import org.pimalaya.client.OfflineClient;
import org.pimalaya.client.Transport;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;

import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * The half of a driver every domain shares, run by the calendar's real
 * engine over a fake bridge client.
 *
 * <p>It pins the pass, not the protocol: a sync finding the remote content
 * changed drops the body and leaves the placement below full; the hydrate must
 * put it back, or a domain listing by body empties on the first remote edit.
 */
@RunWith(RobolectricTestRunner.class)
public class PimdirEngineTest {
    private static final String EMAIL = "jane@example.com";
    private static final String URL = "msgraph://example/work";

    private static final String BODY = ical("ev-1", "Standup");
    private static final String EDITED = ical("ev-1", "Moved");

    private PimdirDb pimdir;
    private EventStore events;
    private Remote remote;
    private CalendarEngine engine;
    private String collection;

    private static String ical(String uid, String summary) {
        return "BEGIN:VCALENDAR\r\nVERSION:2.0\r\nBEGIN:VEVENT\r\nUID:" + uid + "\r\n"
                + "DTSTART:20261008T090000Z\r\nSUMMARY:" + summary + "\r\nEND:VEVENT\r\n"
                + "END:VCALENDAR\r\n";
    }

    /**
     * A calendar whose remote is a map of event id to (revision, body), each
     * listing whole.
     */
    private static final class Remote extends CalendarClient {
        final Map<String, String[]> members = new LinkedHashMap<>();

        /** Every event the pass asked to read, in order, across rounds. */
        final List<String> fetched = new ArrayList<>();

        @Override
        public EventDelta syncEvents(
                Transport transport, Account account, String calendarUrl, String cursor) {
            List<EventRef> changed = new ArrayList<>();
            for (Map.Entry<String, String[]> member : members.entrySet()) {
                changed.add(new EventRef(member.getKey(), member.getValue()[0]));
            }
            return new EventDelta(changed, List.of(), List.of(), null, true);
        }

        @Override
        public List<Event> multigetEvents(
                Transport transport, Account account, String calendarUrl, List<String> ids) {
            List<Event> read = new ArrayList<>();
            for (String id : ids) {
                fetched.add(id);
                String[] member = members.get(id);
                if (member != null) {
                    read.add(new Event(id, member[0], member[1]));
                }
            }
            return read;
        }
    }

    @Before
    public void setUp() {
        Context context = RuntimeEnvironment.getApplication();
        pimdir = new PimdirDb(context);
        events = new EventStore(context, pimdir);
        events.replaceCalendars(
                EMAIL, List.of(new Calendar("work", "work", URL, null, null, "", true)));
        collection = events.loadCalendars().get(0).id;

        remote = new Remote();
        engine =
                new CalendarEngine(
                        pimdir,
                        new Clients(
                                new AccountClient(), new ContactClient(), remote, new MailClient(),
                                new OfflineClient()),
                        new RemoteAccount(
                                new Transport(),
                                new Account("msgraph://example", EMAIL, "token"),
                                new PimdirAccount(context).idOf(EMAIL)));
        remote.members.put("ev-1", new String[] {"etag-1", BODY});
        engine.sync(collection);
    }

    /** The bodies the store holds, by event id. */
    private Map<String, String> stored() {
        Map<String, String> bodies = new LinkedHashMap<>();
        for (EventStore.StoredEvent event : events.loadEvents()) {
            if (event.collectionId.equals(collection)) {
                bodies.put(event.id, event.ical());
            }
        }
        return bodies;
    }

    @Test
    public void aFirstPassReadsWhatItEnumerated() {
        assertEquals(Map.of("ev-1", BODY), stored());
    }

    @Test
    public void aMemberTheRemoteChangedIsReadAgainRatherThanLost() {
        remote.fetched.clear();
        remote.members.put("ev-1", new String[] {"etag-2", EDITED});
        engine.sync(collection);

        // NOTE: the merge drops the body when the revision moves, on purpose;
        // the hydrate beside it is the only thing that puts one back.
        assertEquals(Map.of("ev-1", EDITED), stored());
        assertEquals(List.of("ev-1"), remote.fetched);
    }

    @Test
    public void aQuietPassReadsNothing() {
        remote.fetched.clear();
        engine.sync(collection);

        // NOTE: nothing moved, so nothing is read: the whole point of asking
        // what changed rather than asking for everything.
        assertTrue(remote.fetched.isEmpty());
        assertEquals(Map.of("ev-1", BODY), stored());
    }

    @Test
    public void aMemberTheRemoteNoLongerHoldsLeaves() {
        // NOTE: another member listed: a listing naming none parks the round
        // rather than finding every member absent (pimdir SYNC §5, §8).
        remote.members.clear();
        remote.members.put("ev-2", new String[] {"etag-1", ical("ev-2", "Standup")});
        engine.sync(collection);

        assertEquals(Set.of("ev-2"), stored().keySet());
    }

    @Test
    public void anEmptiedCollectionParksRatherThanDroppingEverything() {
        remote.members.clear();
        engine.sync(collection);

        assertEquals(Map.of("ev-1", BODY), stored());
        // NOTE: kept for the user to settle (pimdir SYNC §5), whose
        // acceptance the next run closes the round with.
        assertEquals(
                List.of(new ParkedRounds.Parked(collection, 1, 1)), pimdir.parked().unoffered());
        engine.sync(collection);
        assertEquals("parked again", Map.of("ev-1", BODY), stored());

        pimdir.parked().accept(List.of(collection));
        engine.sync(collection);
        assertEquals("accepted, the absence retires it", Map.of(), stored());
        assertFalse(pimdir.parked().accepts(collection));
    }

    @Test
    public void aDownloadCountsWhatHasBeenRead() {
        for (int index = 0; index < 130; index++) {
            String id = "new-" + index;
            remote.members.put(id, new String[] {"etag-1", ical(id, "Event " + id)});
        }
        List<String> told = new ArrayList<>();
        engine.progress =
                new PimdirEngine.Progress() {
                    @Override
                    public void step(PimDomain domain, int stage, int count) {
                        if (stage == PimdirEngine.Progress.STAGE_DOWNLOAD) {
                            told.add("step " + stage + " " + count);
                        }
                    }

                    @Override
                    public void advance(PimDomain domain, int stage, int done, int total) {
                        if (stage == PimdirEngine.Progress.STAGE_DOWNLOAD) {
                            told.add(stage + ": " + done + " of " + total);
                        }
                    }
                };
        engine.sync(collection);

        // NOTE: the naming read goes 64 bodies at a time, and the bar
        // follows the reads that landed, never ahead of them.
        int download = PimdirEngine.Progress.STAGE_DOWNLOAD;
        assertEquals(
                List.of(
                        "step " + download + " 130",
                        download + ": 64 of 130",
                        download + ": 128 of 130",
                        download + ": 130 of 130"),
                told);
    }

    @Test
    public void aLargeProjectionTellsOncePerPercent() {
        int told = 0;
        for (int done = 1; done <= 1000; done++) {
            if (PimdirEngine.tells(done, 1000)) {
                told += 1;
            }
        }
        assertEquals(100, told);
        assertFalse(PimdirEngine.tells(9, 1000));
        assertTrue(PimdirEngine.tells(10, 1000));
        assertTrue(PimdirEngine.tells(1000, 1000));
    }

    @Test
    public void aSmallStepTellsEveryItem() {
        for (int done = 1; done <= 3; done++) {
            assertTrue(PimdirEngine.tells(done, 3));
        }
    }

    @Test
    public void nothingCountedIsNeverTold() {
        assertFalse(PimdirEngine.tells(0, 10));
        assertFalse(PimdirEngine.tells(1, 0));
    }
}
