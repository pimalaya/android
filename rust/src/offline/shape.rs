//! # Shape
//!
//! The statements the app runs on pimdir.db: io-pimdir's canonical text
//! where SQLite 3.18 runs it, the app's own text where it does not, and the
//! app's own statements beside them, all served to Java by name.
//!
//! One on-disk format (STORAGE §4.1): the schema is the canonical
//! migrations alone, which load on 3.18, and pimdir.db holds nothing else
//! (§6). The canonical statements need 3.37 (`RETURNING`, upserts, `UPDATE
//! ... FROM`, the `STRICT` table of the list parameters); an implementation
//! may run text of its own keeping each statement's name, parameters,
//! columns and effect (§4.4). Those it rewrites are the files under
//! pimdir/queries/read/, queue/ and owner/, each naming the digest of the
//! canonical text it was forked from, so a pin moving that text fails the
//! tests until the fork is read again. A file may hold several statements,
//! run in order in one transaction under its one name: the write then the
//! read standing for a `RETURNING`, the update then the insert standing for
//! an upsert. pimdir/queries/app/ holds the statements of the app's own,
//! which the Java owner runs and no profile names; one holding `:inner` is
//! a read over another read, which Java's `PimdirSql.wrap` puts there and
//! its `-- Wraps:` line names.
//!
//! The text is the `pimalaya-android` shape. The store records no shape:
//! storage-v1 has one on-disk format and no `store_meta.shape` (STORAGE
//! §4.1, §6), so a store the canonical text wrote is the same store, and
//! the app states its conformance as `storage-v1.0.0 owner (own statement
//! text), sync-v1.0.0 engine` (§17).

use std::collections::BTreeMap;

use io_pimdir::sql;

include!(concat!(env!("OUT_DIR"), "/shape.rs"));

/// Every statement the app serves, by name: the canonical text, each fork
/// in place of its canonical statement, then the app's own.
pub fn statements() -> BTreeMap<&'static str, &'static str> {
    let mut statements: BTreeMap<_, _> = sql::all().collect();
    for (name, _, text) in SHAPE {
        statements.insert(name, text);
    }
    statements
}

/// Every migration the app runs, in order: the canonical ones, the store's
/// one format.
pub fn migrations() -> &'static [&'static str] {
    sql::MIGRATIONS
}

#[cfg(test)]
mod tests;
