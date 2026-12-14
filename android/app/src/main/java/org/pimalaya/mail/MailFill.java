package org.pimalaya.mail;

import android.content.Context;

import java.util.HashSet;
import java.util.List;
import java.util.Set;
import org.pimalaya.account.AccountActivation;
import org.pimalaya.account.MergedFilter;
import org.pimalaya.account.PimDomain;

/**
 * Which mailbox the background fill lists next, a chunk at a time.
 *
 * <p>Every mailbox never listed first, so the account's first chunks all land
 * before any fill chunk; then the list reaches the most recent floor, so that
 * mailbox fills first, as a k-way merge draws. A chunk is {@link
 * MailEngine#FILL_CHUNK} messages, never a time span; account-wide steps
 * (Gmail, JMAP) are not filled.
 */
public final class MailFill {
    private MailFill() {}

    /**
     * The mailbox the fill lists next, null once all are whole within bound.
     *
     * <p>A mailbox never listed first, the inbox and the sent mail before the
     * others; then the inbox and the sent mail, then the others, each by the
     * most recent floor.
     */
    static MailStore.Edge next(List<MailStore.Edge> edges) {
        for (String role : new String[] {"inbox", "sent", null}) {
            for (MailStore.Edge edge : edges) {
                boolean kind = role == null ? !isLeading(edge.role) : role.equals(edge.role);
                if (kind && !edge.listed) {
                    return edge;
                }
            }
        }
        MailStore.Edge first = deepest(edges, true);
        return first != null ? first : deepest(edges, false);
    }

    /** The listed mailbox holding the most recent floor, of a kind. */
    private static MailStore.Edge deepest(List<MailStore.Edge> edges, boolean leading) {
        MailStore.Edge best = null;
        for (MailStore.Edge edge : edges) {
            if (leading != isLeading(edge.role) || !edge.listed || edge.limit == null) {
                continue;
            }
            if (best == null || edge.limit.compareTo(best.limit) > 0) {
                best = edge;
            }
        }
        return best;
    }

    private static boolean isLeading(String role) {
        return "inbox".equals(role) || "sent".equals(role);
    }

    /**
     * An account's mailboxes the fill lists and how far their chunks reached,
     * read afresh from the store.
     *
     * <p>An account that is off syncs nothing, the background fill included,
     * nor does a mailbox the filter unticks; one stepped through account-wide
     * (Gmail, JMAP) holds what its steps brought.
     */
    static List<MailStore.Edge> edges(Context context, MailStore mail, String accountEmail) {
        MergedFilter filter = MergedFilter.of(context, PimDomain.MAIL);
        List<MailStore.Edge> edges = mail.edges();
        edges.removeIf(
                edge ->
                        !edge.accountEmail.equals(accountEmail)
                                || edge.allMail
                                || !filter.chosen(edge.collection)
                                || !AccountActivation.enabled(context, edge.accountEmail));
        return edges;
    }

    /** How a fill queue ended. */
    public enum Step {
        /** Not allowed now (background, metered, another sync): resumed later. */
        PAUSED,
        /** Every mailbox is whole within its bound. */
        DONE,
        /** A chunk failed: stopped, resumed later. */
        FAILED,
    }

    /**
     * One account's listing queue, which its listing jobs take from as each
     * is free (Older mail fills in behind).
     *
     * <p>A mailbox under way is never taken twice, and goes back in the queue
     * once its chunk is written, read afresh from the store's floors; a
     * failed chunk stops the queue. Nothing is held but store coverage, so a
     * stopped fill resumes from the floors reached.
     */
    public static final class Queue {
        private final Context context;
        private final MailStore mail;
        private final String accountEmail;

        /** The mailboxes a job holds, by collection. */
        private final Set<String> busy = new HashSet<>();

        private boolean failed;

        /** The queue of one account's mailboxes in {@code mail}. */
        public Queue(Context context, MailStore mail, String accountEmail) {
            this.context = context;
            this.mail = mail;
            this.accountEmail = accountEmail;
        }

        /**
         * The mailbox a free job lists next, null once there is none for it:
         * the fill paused or failed, every other mailbox under way or whole.
         *
         * @param allowed whether the fill may go on now: foreground,
         *     unmetered, no other sync
         */
        public synchronized MailStore.Edge take(boolean allowed) {
            if (failed || !allowed) {
                return null;
            }
            List<MailStore.Edge> edges = edges(context, mail, accountEmail);
            edges.removeIf(edge -> busy.contains(edge.collection));
            MailStore.Edge edge = next(edges);
            if (edge != null) {
                busy.add(edge.collection);
            }
            return edge;
        }

        /** A job's mailbox is back, its chunk written or failed. */
        public synchronized void done(String collection, boolean landed) {
            busy.remove(collection);
            if (!landed) {
                failed = true;
            }
        }

        /**
         * How the queue ended, once its jobs are done.
         *
         * @param allowed whether the fill may go on now, as {@link #take}
         */
        public synchronized Step outcome(boolean allowed) {
            if (failed) {
                return Step.FAILED;
            }
            if (!allowed) {
                return Step.PAUSED;
            }
            return next(edges(context, mail, accountEmail)) == null ? Step.DONE : Step.PAUSED;
        }
    }
}
