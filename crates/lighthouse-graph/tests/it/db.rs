//! The database files the stores of the project share.

use lighthouse_graph::db;

#[test]
fn checkpoint() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.db");
    let conn = db::open(&path).unwrap();
    conn.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1)")
        .unwrap();
    let log = || {
        std::fs::metadata(dir.path().join("a.db-wal"))
            .unwrap()
            .len()
    };
    assert!(log() > 0);

    db::checkpoint(&conn).unwrap();

    assert_eq!(log(), 0);
}
