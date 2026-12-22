use rusqlite::{Connection, ffi};

use super::{checkpoint, is_damage, is_incremental, open, remove, vacuum};

#[test]
fn only_a_corrupt_or_foreign_file_is_damage() {
    let failure = |code| rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);

    assert!(is_damage(&failure(ffi::SQLITE_CORRUPT)));
    assert!(is_damage(&failure(ffi::SQLITE_NOTADB)));
    assert!(!is_damage(&failure(ffi::SQLITE_BUSY)));
    assert!(!is_damage(&failure(ffi::SQLITE_LOCKED)));
    assert!(!is_damage(&failure(ffi::SQLITE_READONLY)));
}

#[test]
fn a_database_is_removed_with_its_log() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let held = Connection::open(&path).unwrap();
    held.pragma_update(None, "journal_mode", "WAL").unwrap();
    held.execute_batch("CREATE TABLE t(a)").unwrap();

    remove(&path).unwrap();
    remove(&path).unwrap();

    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// A database of 64 rows of a page each, all but the first deleted.
fn emptied(conn: &Connection) {
    conn.execute_batch(
        "CREATE TABLE t(a);
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 64)
         INSERT INTO t SELECT zeroblob(4096) FROM n;
         DELETE FROM t WHERE rowid > 1;",
    )
    .unwrap();
}

fn free_pages(conn: &Connection) -> i64 {
    conn.pragma_query_value(None, "freelist_count", |row| row.get(0))
        .unwrap()
}

#[test]
fn an_opened_database_is_in_wal_mode() {
    let dir = tempfile::tempdir().unwrap();

    let conn = open(&dir.path().join("a.db")).unwrap();

    let mode: String = conn
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
}

#[test]
fn only_a_file_made_to_return_pages_by_steps_is_incremental() {
    let dir = tempfile::tempdir().unwrap();
    let plain = Connection::open(dir.path().join("plain.db")).unwrap();
    plain.execute_batch("CREATE TABLE t(a)").unwrap();

    assert!(is_incremental(&open(&dir.path().join("a.db")).unwrap()).unwrap());
    assert!(!is_incremental(&plain).unwrap());
}

#[test]
fn vacuum_returns_as_many_free_pages_as_asked_and_all_for_none() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open(&dir.path().join("a.db")).unwrap();
    emptied(&conn);
    let free = free_pages(&conn);

    vacuum(&conn, 3).unwrap();
    assert_eq!(free_pages(&conn), free - 3);
    vacuum(&conn, 0).unwrap();
    assert_eq!(free_pages(&conn), 0);
}

#[test]
fn a_checkpoint_empties_the_log() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open(&dir.path().join("a.db")).unwrap();
    emptied(&conn);
    let log = || {
        std::fs::metadata(dir.path().join("a.db-wal"))
            .unwrap()
            .len()
    };
    assert!(log() > 0);

    checkpoint(&conn).unwrap();

    assert_eq!(log(), 0);
}
