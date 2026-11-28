package org.pimalaya.account;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotEquals;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

/**
 * Which domains share one browser grant.
 *
 * <p>One per API for Microsoft, whose tokens name one audience; one for all of
 * Google, whose tokens serve every API granted.
 */
public class OauthTest {
    private static final String GMAIL = "https://mail.google.com/";
    private static final String CALENDAR = "https://www.googleapis.com/auth/calendar";
    private static final String CONTACTS = "https://www.googleapis.com/auth/contacts";

    private static String google(String scope) {
        return Oauth.audience(Oauth.GOOGLE_AUTH_ENDPOINT, null, scope);
    }

    private static String microsoft(String scope) {
        return Oauth.audience(Oauth.MICROSOFT_AUTH_ENDPOINT, null, scope);
    }

    @Test
    public void googleMailCalendarsAndContactsAreOneConsent() {
        assertEquals(google(GMAIL), google(CALENDAR));
        assertEquals(google(GMAIL), google(CONTACTS));
    }

    @Test
    public void microsoftOutlookAndGraphAreTwoConsentsAndGraphIsOne() {
        String outlook =
                microsoft("https://outlook.office.com/IMAP.AccessAsUser.All offline_access");
        String graphMail =
                microsoft("https://graph.microsoft.com/Mail.ReadWrite offline_access");
        String graphCalendars = microsoft("Calendars.ReadWrite offline_access");

        assertNotEquals(outlook, graphMail);
        assertEquals(graphMail, graphCalendars);
    }

    @Test
    public void aResourceNamesTheAudienceOutsideGoogle() {
        assertEquals(
                "https://api.example.org/",
                Oauth.audience(
                        "https://auth.example.org/authorize", "https://api.example.org/", "mail"));
    }

    @Test
    public void scopesUniteInOrderEachOnce() {
        assertEquals(
                GMAIL + " " + CALENDAR + " " + CONTACTS,
                Oauth.union(GMAIL + " " + CALENDAR, null, " " + CALENDAR + "  " + CONTACTS));
        assertNull(Oauth.union(null, ""));
    }

    @Test
    public void aGrantCoversOnlyScopesItRecords() {
        assertTrue(Oauth.covers(GMAIL + " " + CONTACTS, GMAIL));
        assertFalse(Oauth.covers(CONTACTS, GMAIL));
        assertFalse(Oauth.covers(null, GMAIL));
        assertFalse(Oauth.covers(GMAIL, null));
    }

    /**
     * The app's own clients sign in only to their provider's hosts.
     *
     * <p>A configuration naming Google's sign-in beside another IMAP host gets
     * a generic grant, so the consented token never reaches it.
     */
    @Test
    public void theShippedClientSignsInToItsProviderOnly() {
        assertEquals(
                Oauth.Shipped.GOOGLE,
                Oauth.shipped(
                        Oauth.GOOGLE_AUTH_ENDPOINT,
                        java.util.List.of(
                                "google://jane@gmail.com", "https://www.googleapis.com/calendar/v3/")));
        // NOTE: Gmail is reached over its API alone (drop-google-imap).
        assertNull(
                Oauth.shipped(
                        Oauth.GOOGLE_AUTH_ENDPOINT,
                        java.util.List.of("imaps://imap.gmail.com:993", "smtps://smtp.gmail.com:465")));
        assertNull(
                Oauth.shipped(
                        Oauth.GOOGLE_AUTH_ENDPOINT,
                        java.util.List.of("imaps://imap.evil.example:993")));
        assertEquals(
                Oauth.Shipped.MICROSOFT,
                Oauth.shipped(
                        Oauth.MICROSOFT_AUTH_ENDPOINT,
                        java.util.List.of(
                                "imaps://outlook.office365.com:993", "msgraph://jane@outlook.com")));
        assertNull(
                Oauth.shipped(
                        Oauth.MICROSOFT_AUTH_ENDPOINT,
                        java.util.List.of("smtps://smtp.evil.example:465")));
        assertNull(
                Oauth.shipped(
                        "https://auth.example.org/authorize",
                        java.util.List.of("imaps://imap.gmail.com:993")));
    }

    /**
     * A shipped client asks for its provider's scopes, nothing a config adds:
     * Google's CardDAV scope neither, its contacts going over the People API.
     */
    @Test
    public void theShippedClientAsksForFixedScopes() {
        assertEquals(
                GMAIL + " " + CONTACTS,
                Oauth.fixedScope(
                        Oauth.Shipped.GOOGLE,
                        GMAIL + " https://www.googleapis.com/auth/drive " + CONTACTS));
        assertEquals(
                CONTACTS,
                Oauth.fixedScope(
                        Oauth.Shipped.GOOGLE,
                        "https://www.googleapis.com/auth/carddav " + CONTACTS));
        assertEquals(
                "https://outlook.office.com/IMAP.AccessAsUser.All offline_access",
                Oauth.fixedScope(
                        Oauth.Shipped.MICROSOFT,
                        "https://outlook.office.com/IMAP.AccessAsUser.All Files.ReadWrite.All offline_access"));
        assertNull(Oauth.fixedScope(Oauth.Shipped.GOOGLE, "https://www.googleapis.com/auth/drive"));
    }

    /**
     * Google's calendars are asked as the full calendar scope, with the tasks,
     * whether discovery names it or an older grant holds the events and the
     * calendar list.
     */
    @Test
    public void googlesCalendarIsAskedAsTheFullScope() {
        String events = "https://www.googleapis.com/auth/calendar.events";
        String list = "https://www.googleapis.com/auth/calendar.calendarlist.readonly";
        String tasks = "https://www.googleapis.com/auth/tasks";
        Oauth.Shipped google = Oauth.Shipped.GOOGLE;

        assertEquals(
                CALENDAR + " " + tasks,
                Oauth.fixedScope(google, Oauth.withTasks(google, CALENDAR)));
        assertEquals(
                CALENDAR + " " + tasks,
                Oauth.fixedScope(google, Oauth.withTasks(google, events + " " + list)));
        assertEquals(
                GMAIL + " " + CALENDAR + " " + tasks + " " + CONTACTS,
                Oauth.fixedScope(
                        google,
                        GMAIL + " " + events + " " + list + " " + tasks + " " + CONTACTS));
        assertEquals(
                events + " " + list + " " + tasks,
                Oauth.domainScope(
                        PimDomain.CALENDAR, GMAIL + " " + events + " " + list + " " + tasks));
    }

    /** The full calendar scope covers an older grant's events and list. */
    @Test
    public void theFullCalendarCoversTheOlderEventsAndList() {
        String older =
                GMAIL
                        + " https://www.googleapis.com/auth/calendar.events"
                        + " https://www.googleapis.com/auth/calendar.calendarlist.readonly";

        assertTrue(Oauth.covers(GMAIL + " " + CALENDAR, older));
        assertFalse(Oauth.covers(CALENDAR, older));
        assertFalse(Oauth.covers(older, GMAIL + " " + CALENDAR));
    }
}
