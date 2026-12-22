use rusqlite::{Connection, ffi};

use super::{is_damage, remove};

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
