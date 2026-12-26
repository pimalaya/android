package org.pimalaya;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.robolectric.Shadows.shadowOf;

import android.content.Context;
import android.os.Looper;
import android.view.View;
import android.view.ViewParent;
import android.widget.ImageView;
import android.widget.ListAdapter;
import android.widget.ListView;
import android.widget.TextView;

import androidx.swiperefreshlayout.widget.SwipeRefreshLayout;

import org.junit.Before;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.pimalaya.account.AccountCredential;
import org.pimalaya.account.PimDomain;
import org.pimalaya.account.SecureStore;
import org.pimalaya.calendar.CalendarEngine;
import org.pimalaya.calendar.CalendarParts;
import org.pimalaya.calendar.EventStore;
import org.pimalaya.calendar.RemoteAccount;
import org.pimalaya.client.Account;
import org.pimalaya.client.AccountClient;
import org.pimalaya.client.Addressbook;
import org.pimalaya.client.Calendar;
import org.pimalaya.client.CalendarClient;
import org.pimalaya.client.Clients;
import org.pimalaya.client.ContactClient;
import org.pimalaya.client.Event;
import org.pimalaya.client.EventDelta;
import org.pimalaya.client.EventRef;
import org.pimalaya.client.EventTarget;
import org.pimalaya.client.MailClient;
import org.pimalaya.client.OfflineClient;
import org.pimalaya.client.Task;
import org.pimalaya.client.Transport;
import org.pimalaya.pimdir.PimdirAccount;
import org.pimalaya.pimdir.PimdirDb;
import org.pimalaya.task.TaskStore;
import org.pimalaya.task.TaskWrites;
import org.pimalaya.task.TasksList;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.RuntimeEnvironment;
import org.robolectric.android.controller.ActivityController;
import org.robolectric.shadows.ShadowLog;

import java.lang.reflect.Field;
import java.util.ArrayList;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;

/** The Tasks tab around a calendar pass: its pull, and its rows after one. */
@RunWith(RobolectricTestRunner.class)
public class TasksTabSyncTest {
    private static final String EMAIL = "jane@gmail.com";
    private static final String LIST = "google://" + EMAIL + "/tasks/list-1";
    private static final String ANN = "ann@example.org";

    /** An account's servers, each listing nothing and counting its listings. */
    private static final class Listings {
        final AtomicInteger calendars = new AtomicInteger();
        final AtomicInteger addressbooks = new AtomicInteger();

        /** The bridge client the activity syncs through. */
        final Clients clients =
                new Clients(
                        new AccountClient(),
                        new ContactClient() {
                            @Override
                            public List<Addressbook> listAddressbooks(
                                    Transport transport, Account account) {
                                addressbooks.incrementAndGet();
                                return List.of();
                            }
                        },
                        new CalendarClient() {
                            @Override
                            public List<Calendar> listCalendars(
                                    Transport transport, Account account) {
                                calendars.incrementAndGet();
                                return List.of();
                            }
                        },
                        new MailClient(),
                        new OfflineClient());
    }

    /** One Google task list, filing each create under an id of its own. */
    private static final class Google extends CalendarClient {
        /** The tasks by id, as (ETag, Google's copy). */
        final Map<String, String[]> tasks = new LinkedHashMap<>();

        @Override
        public EventDelta syncEvents(
                Transport transport, Account account, String calendarUrl, String cursor) {
            List<EventRef> changed = new ArrayList<>();
            List<Event> bodies = new ArrayList<>();
            for (Map.Entry<String, String[]> task : tasks.entrySet()) {
                changed.add(new EventRef(task.getKey(), task.getValue()[0]));
                bodies.add(new Event(task.getKey(), task.getValue()[0], task.getValue()[1]));
            }
            return new EventDelta(changed, bodies, List.of(), "t", cursor == null);
        }

        @Override
        public List<Event> multigetEvents(
                Transport transport, Account account, String calendarUrl, List<String> ids) {
            List<Event> read = new ArrayList<>();
            for (String id : ids) {
                String[] held = tasks.get(id);
                if (held != null) {
                    read.add(new Event(id, held[0], held[1]));
                }
            }
            return read;
        }

        @Override
        public EventRef createEvent(
                Transport transport, Account account, EventTarget target, String ical) {
            String id = "g" + (tasks.size() + 1);
            tasks.put(id, new String[] {"e1", ical});
            return new EventRef(id, "e1");
        }
    }

    private Context context;

    @Before
    public void setUp() {
        FakeAndroidKeyStore.install();
        context = RuntimeEnvironment.getApplication();
    }

    @Test
    public void pullingTheTasksListSyncsTheCalendars() throws Exception {
        // NOTE: the activity's bridge client swapped before it is created,
        // so its real sync reaches the fake servers.
        Listings listings = new Listings();
        ActivityController<MainActivity> controller = Robolectric.buildActivity(MainActivity.class);
        Field clients = MainActivity.class.getDeclaredField("clients");
        clients.setAccessible(true);
        clients.set(controller.get(), listings.clients);
        MainActivity host = controller.create().get();
        SecureStore accounts = new SecureStore(context);
        for (PimDomain domain : List.of(PimDomain.CALENDAR, PimDomain.CONTACTS)) {
            accounts.connect(
                    ANN, domain, "https://dav.example.org/", null,
                    AccountCredential.password(ANN, "secret"));
        }

        ViewParent parent = host.findViewById(R.id.tasks_list).getParent();
        assertTrue(
                "the Tasks list sits in a pull-down, not " + parent.getClass().getName(),
                parent instanceof SwipeRefreshLayout);
        SwipeRefreshLayout refresh = (SwipeRefreshLayout) parent;
        // NOTE: the listener a finished drag calls; Robolectric runs no
        // spinner animation to reach it.
        Field listener = SwipeRefreshLayout.class.getDeclaredField("mListener");
        listener.setAccessible(true);
        ((SwipeRefreshLayout.OnRefreshListener) listener.get(refresh)).onRefresh();
        assertFalse("its spinner leaves the wait to the dock", refresh.isRefreshing());
        settle(host);

        assertEquals("the pull syncs the calendars", 1, listings.calendars.get());
        assertEquals("and nothing else", 0, listings.addressbooks.get());
    }

    @Test
    public void aTaskTickedAfterThePassFilingItIsDone() throws Exception {
        MainActivity host = Robolectric.buildActivity(MainActivity.class).create().get();
        PimdirDb pimdir = App.of(context).pimdir();
        Google google = new Google();
        Clients clients =
                new Clients(
                        new AccountClient(), new ContactClient(), google, new MailClient(),
                        new OfflineClient());
        EventStore events = new EventStore(context, pimdir);
        events.replaceCalendars(
                EMAIL, List.of(new Calendar("list-1", "My Tasks", LIST, "", null, "", true, true)));
        EventStore.StoredCalendar list = events.loadCalendars().get(0);
        CalendarParts parts = new CalendarParts(pimdir, clients, events);
        new TaskWrites(parts).add(list, "Call Ann", null, null, Task.NEXT, List.of());
        host.tasksList.reload();
        settle(host);

        // NOTE: the drawer's sync, the create filed under Google's id, then
        // the activity told its calendar pass ended.
        new CalendarEngine(
                        pimdir,
                        clients,
                        new RemoteAccount(
                                null,
                                new Account("google://" + EMAIL, EMAIL, "token"),
                                new PimdirAccount(context).idOf(EMAIL)))
                .sync(list.id);
        assertEquals(List.of("g1"), new ArrayList<>(google.tasks.keySet()));
        host.reload(PimDomain.CALENDAR);
        settle(host);

        tapDisc(host);
        settle(host);

        List<TaskStore.Stored> tasks = new TaskStore(parts).load(context);
        assertEquals(1, tasks.size());
        assertTrue(
                "the disc's tap closes the task, not " + editFailure(),
                tasks.get(0).task.closed());
    }

    @Test
    public void aTapOnTheDiscMarksTheTaskDone() throws Exception {
        MainActivity host = Robolectric.buildActivity(MainActivity.class).create().get();
        PimdirDb pimdir = App.of(context).pimdir();
        Clients clients =
                new Clients(
                        new AccountClient(), new ContactClient(), new Google(),
                        new MailClient(), new OfflineClient());
        EventStore events = new EventStore(context, pimdir);
        events.replaceCalendars(
                EMAIL, List.of(new Calendar("list-1", "My Tasks", LIST, "", null, "", true, true)));
        CalendarParts parts = new CalendarParts(pimdir, clients, events);
        new TaskWrites(parts)
                .add(events.loadCalendars().get(0), "Call Ann", null, null, Task.NEXT, List.of());
        host.tasksList.reload();
        settle(host);

        View open = row(host);
        assertEquals("the disc shows the title's initial, not the list's",
                "C", ((TextView) open.findViewById(R.id.avatar_disc)).getText().toString());
        assertEquals("and no glyph",
                View.GONE, open.findViewById(R.id.avatar_glyph).getVisibility());

        open.findViewById(R.id.avatar_slot).performClick();
        settle(host);

        assertTrue("the disc's tap closes the task, not " + editFailure(),
                new TaskStore(parts).load(context).get(0).task.closed());
        View done = row(host);
        assertEquals("the done task's disc drops its letter",
                "", ((TextView) done.findViewById(R.id.avatar_disc)).getText().toString());
        ImageView glyph = done.findViewById(R.id.avatar_glyph);
        assertEquals("for a glyph", View.VISIBLE, glyph.getVisibility());
        assertEquals("the check",
                R.drawable.ic_check, shadowOf(glyph.getDrawable()).getCreatedFromResId());
    }

    /** Taps the avatar disc of the one task row the Tasks list shows. */
    private static void tapDisc(MainActivity host) {
        row(host).findViewById(R.id.avatar_slot).performClick();
    }

    /** The one task row the Tasks list shows. */
    private static View row(MainActivity host) {
        ListView list = host.findViewById(R.id.tasks_list);
        ListAdapter adapter = list.getAdapter();
        List<View> rows = new ArrayList<>();
        for (int position = 0; position < adapter.getCount(); position++) {
            View row = adapter.getView(position, null, list);
            if (row.findViewById(R.id.avatar_slot) != null) {
                rows.add(row);
            }
        }
        assertEquals("one task row", 1, rows.size());
        return rows.get(0);
    }

    /**
     * Lets the tab's reads, the app's writes and what they post on the main
     * thread run out, a few rounds as each may start another.
     */
    private static void settle(MainActivity host) throws Exception {
        Field field = TasksList.class.getDeclaredField("reads");
        field.setAccessible(true);
        ExecutorService reads = (ExecutorService) field.get(host.tasksList);
        for (int round = 0; round < 4; round++) {
            reads.submit(() -> {}).get(10, TimeUnit.SECONDS);
            host.io.submit(() -> {}).get(10, TimeUnit.SECONDS);
            shadowOf(Looper.getMainLooper()).idle();
        }
    }

    /** The error a task edit logged, none when it went through. */
    private static String editFailure() {
        for (ShadowLog.LogItem item : ShadowLog.getLogsForTag("pimalaya")) {
            if (item.msg.startsWith("task edit failed") && item.throwable != null) {
                return item.throwable.getMessage();
            }
        }
        return "no failure";
    }
}
