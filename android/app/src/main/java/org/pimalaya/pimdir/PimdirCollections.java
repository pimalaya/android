package org.pimalaya.pimdir;

import android.content.Context;
import android.database.Cursor;
import android.database.sqlite.SQLiteDatabase;

import org.pimalaya.client.Addressbook;
import org.pimalaya.client.Calendar;
import org.pimalaya.client.PimdirSql;

import java.util.ArrayList;
import java.util.Comparator;
import java.util.HashMap;
import java.util.HashSet;
import java.util.LinkedHashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * The collection roster inside the pimdir store.
 *
 * <p>Items need their collection first (enforced foreign key). Rows group by
 * {@link PimdirAccount} id and media type kind; the app's book switches are
 * policy, not collection properties, and pimdir has no column for them.
 */
public final class PimdirCollections {
    /**
     * The hidden collection a Gmail account files every stepped message in.
     *
     * <p>All Mail: an archived message lives there alone, so no step reads one
     * twice. Never listed ({@link #list}); a control character, like the
     * outbox, so no server mailbox collides with it.
     */
    public static final String ALL_MAIL = "\u0001all";

    /** The collection name an account's stand-ins are filed under. */
    public static final String ATTACHMENTS = "\u0001attachments";

    /** The role an attachments collection carries (STORAGE section 14). */
    public static final String ATTACHMENTS_ROLE = "attachments";

    /** Where the collections the user may not write into are kept, by id. */
    private static final String READ_ONLY_PREFS = "collections-read-only";

    private static final String READ_ONLY = "ids";

    private final PimdirDb store;
    private final PimdirAccount accounts;
    private final Context context;

    /** The roster of {@code store}. */
    public PimdirCollections(PimdirDb store, Context context) {
        this.store = store;
        this.context = context;
        this.accounts = new PimdirAccount(context);
    }

    /**
     * Replaces one account's collections of a kind with the discovered set.
     *
     * <p>One absent from the complete listing is gone from the backend: really
     * deleted, cascading its items and bindings. Scoped to account and kind,
     * so calendars survive a contacts round.
     */
    public void replace(String accountEmail, String kind, List<Stored> collections) {
        replace(accountEmail, kind, collections, null);
    }

    /**
     * The same, then records {@code source} as syncing every collection
     * listed ({@link #register}) in the same write; null registers none.
     *
     * <p>A roster a server declared: what it lists is synced by that source
     * from this read on, so a copy or a move into one no pass listed is the
     * source's own (pimdir STORAGE §15.6, SYNC §7).
     */
    public void replace(
            String accountEmail, String kind, List<Stored> collections, String source) {
        String account = accounts.idOf(accountEmail);
        SQLiteDatabase db = store.getWritableDatabase();

        db.beginTransaction();
        try {
            Set<String> listed = new LinkedHashSet<>();
            for (Stored collection : collections) {
                listed.add(collection.id);
                upsert(db, collection, account, kind);
            }
            if (source != null) {
                register(db, account, source, listed);
            }

            for (String stale : idsOf(db, account, kind)) {
                // NOTE: a collection a queued action is anchored on stays
                // until the drain settles the row, as STORAGE section 14
                // says (the queue's ON DELETE RESTRICT would refuse the
                // whole replace): a sent mailbox the server renamed while a
                // message waits to go, say. The next replace takes it.
                if (!listed.contains(stale)
                        && !anchorsQueued(db, stale)
                        && (listed.isEmpty() || !holdsUnsent(db, stale))) {
                    PimdirDb.exec(
                            db, "DELETE_COLLECTION", PimdirSql.values("collection", stale));
                }
            }
            db.setTransactionSuccessful();
        } finally {
            db.endTransaction();
        }

        // NOTE: a mailbox's role is the mail roster's own to write
        // (MailStore), from a richer vocabulary than a roster carries here.
        if (!PimdirSummary.MAIL.equals(kind)) {
            restate(collections);
        }
    }

    /**
     * Creates one collection if unknown, else refreshes its name only.
     *
     * <p>The rest belongs to whatever wrote it: the on-device book is seeded
     * on every start this way without resetting anything.
     */
    public void ensure(String id, String accountEmail, String kind, String name) {
        String account = accounts.idOf(accountEmail);
        SQLiteDatabase db = store.getWritableDatabase();

        PimdirDb.exec(
                db,
                "SET_COLLECTION_KIND",
                PimdirSql.values("collection", id, "account", account, "kind", kind));
        PimdirDb.exec(
                db,
                "SET_COLLECTION_NAME",
                PimdirSql.values("collection", id, "account", account, "name", name));
    }

    /**
     * One collection as the store holds it, with the account it belongs to.
     *
     * <p>Also the shape rosters are handed over in, one type for books,
     * calendars and mailboxes alike.
     */
    public static final class Stored {
        /** The collection's store id, namespaced by its account. */
        public final String id;
        /** The account it belongs to. */
        public final String accountEmail;
        /** Its display name. */
        public final String name;
        /** Its description, or null. */
        public final String description;
        /** Its colour, or null. */
        public final String color;

        /** What the source says the collection is for (its role), or null. */
        public final String role;

        /** Whether the user may write into it, as its source last said. */
        public final boolean writable;

        /** A writable collection with no role. */
        public Stored(String id, String accountEmail, String name, String description, String color) {
            this(id, accountEmail, name, description, color, null, true);
        }

        /** A collection with its role and writability. */
        public Stored(
                String id,
                String accountEmail,
                String name,
                String description,
                String color,
                String role,
                boolean writable) {
            this.id = id;
            this.accountEmail = accountEmail;
            this.name = name;
            this.description = description;
            this.color = color;
            this.role = role == null || role.isEmpty() ? null : role;
            this.writable = writable;
        }

        /** Whether its source names it the default of its kind. */
        public boolean isDefault() {
            return Calendar.DEFAULT.equals(role);
        }
    }

    /**
     * Every collection of one kind, ordered by account then name.
     *
     * <p>An unknown account's collection keeps its store id as address rather
     * than drop out. Gmail's All Mail ({@link #ALL_MAIL}) is never listed, see
     * {@link #listAll}.
     */
    public List<Stored> list(String kind) {
        List<Stored> shown = listAll(kind);
        shown.removeIf(stored -> ALL_MAIL.equals(stored.name));
        return shown;
    }

    /** Every collection of one kind, a Gmail account's All Mail among them. */
    public List<Stored> listAll(String kind) {
        // NOTE: pimdir's own roster read, LIST_COLLECTIONS: id, account,
        // kind, name, parent, color, description, sort order, generation,
        // role, then the coverage.
        Set<String> readOnly = readOnly();
        List<String[]> rows = new ArrayList<>();
        String sql = PimdirSql.split(PimdirSql.of("LIST_COLLECTIONS"))[0];
        try (Cursor cursor = PimdirDb.typed(store.getReadableDatabase(), sql, new Object[0])) {
            while (cursor.moveToNext()) {
                if (!kind.equals(cursor.getString(2))) {
                    continue;
                }
                rows.add(
                        new String[] {
                            cursor.getString(0),
                            cursor.isNull(1) ? null : cursor.getString(1),
                            cursor.getString(3),
                            cursor.isNull(6) ? null : cursor.getString(6),
                            cursor.isNull(5) ? null : cursor.getString(5),
                            cursor.isNull(9) ? null : cursor.getString(9),
                        });
            }
        }
        rows.sort(
                Comparator.comparing(
                                (String[] row) -> row[1],
                                Comparator.nullsFirst(Comparator.<String>naturalOrder()))
                        .thenComparing(row -> row[2], String.CASE_INSENSITIVE_ORDER));

        List<Stored> stored = new ArrayList<>(rows.size());
        for (String[] row : rows) {
            String email = row[1] == null ? null : accounts.emailOf(row[1]);
            stored.add(
                    new Stored(
                            row[0],
                            email == null ? row[0] : email,
                            row[2],
                            row[3],
                            row[4],
                            row[5],
                            !readOnly.contains(row[0])));
        }
        return stored;
    }

    /**
     * Records {@code source} as syncing each of {@code collections} of
     * {@code account} (an account id), answering how many {@code sources}
     * rows it added: io-pimdir's {@code PimdirSourceStore::register} (pimdir
     * STORAGE §15.6) over the canonical statements it runs.
     *
     * <p>Each collection ensured ({@code ensure_collection}), then a row with
     * no checkpoint where the source holds none ({@code load_checkpoint},
     * {@code upsert_checkpoint}): a load reads it as no sync state at all, so
     * the source's first pass there is a full listing, and a row held keeps
     * its checkpoint. One write, nested in the caller's transaction if any.
     */
    public static int register(
            SQLiteDatabase db, String account, String source, Iterable<String> collections) {
        int added = 0;
        db.beginTransaction();
        try {
            for (String collection : collections) {
                PimdirDb.exec(
                        db,
                        "ENSURE_COLLECTION",
                        PimdirSql.values("collection", collection, "account", account));
                Map<String, Object> key =
                        PimdirSql.values("collection", collection, "source", source);
                PimdirSql.Bound load = PimdirSql.bind("LOAD_CHECKPOINT", key);
                try (Cursor cursor = PimdirDb.typed(db, load.sql, load.args)) {
                    if (cursor.moveToFirst()) {
                        continue;
                    }
                }
                PimdirDb.exec(
                        db,
                        "UPSERT_CHECKPOINT",
                        PimdirSql.values(
                                "collection", collection, "source", source, "checkpoint", null));
                added++;
            }
            db.setTransactionSuccessful();
        } finally {
            db.endTransaction();
        }
        return added;
    }

    /**
     * Restates the source's role and writability of known collections.
     *
     * <p>The role is pimdir's, writability the app's (no pimdir column). Apart
     * from {@link #replace} so the switches' roster stays.
     */
    public void restate(List<Stored> collections) {
        SQLiteDatabase db = store.getWritableDatabase();
        db.beginTransaction();
        try {
            setRoles(db, collections);
            db.setTransactionSuccessful();
        } finally {
            db.endTransaction();
        }
        setWritable(collections);
    }

    /**
     * A roster read that leaves the roster as it is: restates the role and
     * writability of {@code collections} ({@link #restate}) and records
     * {@code source} as syncing each one the account holds of {@code kind}
     * ({@link #register}), in one write.
     *
     * <p>A collection the store does not hold is left to the next {@link
     * #replace}, never ensured as a bare row.
     */
    public void restate(
            String accountEmail, String kind, String source, List<Stored> collections) {
        String account = accounts.idOf(accountEmail);
        SQLiteDatabase db = store.getWritableDatabase();
        db.beginTransaction();
        try {
            Set<String> held = new HashSet<>(idsOf(db, account, kind));
            List<String> declared = new ArrayList<>();
            for (Stored collection : collections) {
                if (held.contains(collection.id)) {
                    declared.add(collection.id);
                }
            }
            register(db, account, source, declared);
            setRoles(db, collections);
            db.setTransactionSuccessful();
        } finally {
            db.endTransaction();
        }
        setWritable(collections);
    }

    /** Writes the roles of {@code collections}, in the caller's write. */
    private static void setRoles(SQLiteDatabase db, List<Stored> collections) {
        // NOTE: the roles left first, so a default moving from one
        // collection to another is never refused for being held twice.
        for (Stored collection : collections) {
            if (collection.role == null) {
                setRole(db, collection.id, null);
            }
        }
        for (Stored collection : collections) {
            if (collection.role != null) {
                setRole(db, collection.id, collection.role);
            }
        }
    }

    /** Remembers which of {@code collections} the user may write into. */
    private void setWritable(List<Stored> collections) {
        Set<String> readOnly = readOnly();
        for (Stored collection : collections) {
            if (collection.writable) {
                readOnly.remove(collection.id);
            } else {
                readOnly.add(collection.id);
            }
        }
        context.getSharedPreferences(READ_ONLY_PREFS, Context.MODE_PRIVATE)
                .edit()
                .putStringSet(READ_ONLY, readOnly)
                .apply();
    }

    /** The collections the user may not write into, by id (a copy). */
    private Set<String> readOnly() {
        return new HashSet<>(
                context.getSharedPreferences(READ_ONLY_PREFS, Context.MODE_PRIVATE)
                        .getStringSet(READ_ONLY, new HashSet<>()));
    }

    /** pimdir's SET_COLLECTION_ROLE. */
    private static void setRole(SQLiteDatabase db, String collection, String role) {
        Map<String, Object> values = new HashMap<>();
        values.put("collection", collection);
        values.put("role", role);
        PimdirSql.Bound bound = PimdirSql.bind("SET_COLLECTION_ROLE", values);
        PimdirDb.changed(db, bound);
    }

    /** An address book roster in the shape {@link #replace} takes. */
    public static List<Stored> of(String accountEmail, List<Addressbook> books) {
        List<Stored> listed = new ArrayList<>(books.size());
        for (Addressbook book : books) {
            listed.add(
                    new Stored(
                            book.url(),
                            accountEmail,
                            book.name(),
                            book.description(),
                            book.color(),
                            book.role(),
                            book.writable()));
        }
        return listed;
    }

    /** The account's collections of one kind, by id. */
    private static List<String> idsOf(SQLiteDatabase db, String account, String kind) {
        try (Cursor cursor =
                PimdirDb.query(
                        db,
                        "COLLECTIONS_OF_KIND",
                        PimdirSql.values("account", account, "kind", kind))) {
            List<String> ids = new ArrayList<>(cursor.getCount());
            while (cursor.moveToNext()) {
                ids.add(cursor.getString(0));
            }
            return ids;
        }
    }

    /** Changes not synced yet in an account's collections of a kind. */
    public int owing(String accountEmail, String kind, String except) {
        try (Cursor cursor =
                PimdirDb.query(
                        store.getReadableDatabase(),
                        "COUNT_OWING",
                        PimdirSql.values(
                                "account", accounts.idOf(accountEmail),
                                "kind", kind,
                                "except", except))) {
            return cursor.moveToFirst() ? cursor.getInt(0) : 0;
        }
    }

    /**
     * Whether a queued action, pending or parked, is anchored on a collection
     * ({@code collection_holds_actions}, which {@code delete_collection} asks
     * first).
     */
    private static boolean anchorsQueued(SQLiteDatabase db, String collection) {
        try (Cursor cursor =
                PimdirDb.query(
                        db,
                        "COLLECTION_HOLDS_ACTIONS",
                        PimdirSql.values("collection", collection))) {
            return cursor.moveToFirst() && cursor.getInt(0) == 1;
        }
    }

    /**
     * Whether a collection holds a body its server has not got: a create
     * never pushed, the destination of a staged move included, or an edit.
     *
     * <p>Dropped with it, the move's source would push a plain delete.
     */
    private static boolean holdsUnsent(SQLiteDatabase db, String collection) {
        try (Cursor cursor =
                PimdirDb.query(
                        db,
                        "COLLECTION_HOLDS_UNSENT",
                        PimdirSql.values(
                                "collection", collection, "source", PimdirStorage.SERVER))) {
            return cursor.moveToFirst() && cursor.getInt(0) == 1;
        }
    }

    /**
     * Writes one collection row, leaving everything the store owns alone.
     *
     * <p>Notably the generation and the conflict policy: a re-listing is a
     * refresh of what the backend says, not a reset of what the store has
     * learned since.
     */
    private static void upsert(
            SQLiteDatabase db, Stored collection, String account, String kind) {
        String id = collection.id;
        String name = collection.name;
        String description = collection.description;
        String color = collection.color;

        Map<String, Object> values = PimdirSql.values("collection", id, "account", account);
        values.put("kind", kind);
        values.put("name", name == null ? id : name);
        values.put("description", description);
        values.put("color", color);
        PimdirDb.exec(db, "WRITE_COLLECTION", values);
    }
}
