//! The settings a cache database is opened with and the upkeep it gets. What
//! is kept in it, and when a file is replaced, is the owner's.

use std::{fs, io, path::Path, time::Duration};

use rusqlite::{Connection, ErrorCode};

/// `PRAGMA auto_vacuum` value of `INCREMENTAL`.
const INCREMENTAL: i64 = 2;

/// How long a write waits for another process that has the file.
const BUSY: Duration = Duration::from_secs(5);

/// Opens `path`, creating it, in WAL mode and `auto_vacuum = INCREMENTAL`.
pub fn open(path: &Path) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(BUSY)?;
    // Before the first table: a file made without it takes it by a VACUUM.
    conn.pragma_update(None, "auto_vacuum", INCREMENTAL)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(conn)
}

/// Whether the file of `conn` returns free pages by steps.
pub fn is_incremental(conn: &Connection) -> rusqlite::Result<bool> {
    let mode: i64 = conn.pragma_query_value(None, "auto_vacuum", |row| row.get(0))?;
    Ok(mode == INCREMENTAL)
}

/// Whether the file is not a usable database, as opposed to being busy or
/// unwritable.
pub fn is_damage(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(failure, _)
            if matches!(failure.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// Removes the database at `path` with its log and shared memory; a file that
/// is not there is no failure.
pub fn remove(path: &Path) -> io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::remove_file(name) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Returns up to `pages` free pages to the system, all of them for `0`. The
/// pragma frees a page at each step.
pub fn vacuum(conn: &Connection, pages: u32) -> rusqlite::Result<()> {
    let mut statement = conn.prepare(&format!("PRAGMA incremental_vacuum({pages})"))?;
    let mut steps = statement.query([])?;
    while steps.next()?.is_some() {}
    Ok(())
}

/// Moves the log into the file and empties it.
pub fn checkpoint(conn: &Connection) -> rusqlite::Result<()> {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
}

#[cfg(test)]
mod tests;
