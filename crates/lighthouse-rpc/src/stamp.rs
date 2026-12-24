//! What tells one build of a plugin from another. Everything that keeps or
//! watches what a plugin answers keys it by this.

use std::{fs, path::Path, time::SystemTime, time::UNIX_EPOCH};

use lighthouse_protocol as wire;
use lighthouse_protocol::hash::{self, Hasher};

use crate::Found;

/// Entries of the plugin directory that identify a build; a directory with
/// more is not read further.
const MAX_ENTRIES: usize = 20_000;
/// Directories of a plugin that never change what it answers.
const SKIPPED: [&str; 4] = ["node_modules", "__pycache__", "rules", ".git"];

impl Found {
    /// A stamp that changes with the binary the plugin runs, the files beside
    /// it (a plugin that is a script runs files other than the one it is
    /// started by), the files of `root` its arguments name, its manifest
    /// version and the protocol and host that read its answers. `None` when
    /// the build cannot be identified: a bare command found on the `PATH`, an
    /// unreadable binary, a directory too large to stamp.
    pub fn build_stamp(&self, root: &Path) -> Option<String> {
        let mut hash = Hasher::new();
        let program = fs::metadata(self.command_path()?).ok()?;
        feed(&mut hash, "", &program);
        for part in [
            self.resource.spec.version.as_str(),
            wire::VERSION,
            env!("CARGO_PKG_VERSION"),
        ] {
            hash.update(part.as_bytes());
            hash.update([0]);
        }
        let mut seen = 0;
        stamp(&self.dir, &self.dir, &mut hash, &mut seen)?;
        let root = root.canonicalize().ok()?;
        for arg in self.args() {
            let Ok(named) = root.join(arg).canonicalize() else {
                continue;
            };
            if named.starts_with(&root) && named.is_file() {
                feed(&mut hash, arg, &fs::metadata(named).ok()?);
            }
        }
        Some(hash.hex())
    }
}

/// The identity of the answers of the process that `found` starts in `root`
/// with `env`: the build and the environment. A build that cannot be
/// identified has an identity no other start has, so that nothing it answered
/// is read again; `false` says so.
pub(crate) fn identity(found: &Found, root: &Path, env: &[(String, String)]) -> (String, bool) {
    let build = found.build_stamp(root);
    let identified = build.is_some();
    let build = build.unwrap_or_else(|| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        format!("{}:{}", std::process::id(), now.as_nanos())
    });
    (
        hash::sha256(format!("{build}{env:?}").as_bytes()),
        identified,
    )
}

/// Feeds `hash` the relative path, size and modification time of every file
/// under `dir`, in path order. `None` past [`MAX_ENTRIES`] or on a directory
/// that cannot be read.
fn stamp(root: &Path, dir: &Path, hash: &mut Hasher, seen: &mut usize) -> Option<()> {
    let mut entries: Vec<_> = fs::read_dir(dir).ok()?.collect::<Result<_, _>>().ok()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        *seen += 1;
        if *seen > MAX_ENTRIES {
            return None;
        }
        let name = entry.file_name();
        let meta = fs::symlink_metadata(entry.path()).ok()?;
        if meta.is_dir() {
            if !SKIPPED.iter().any(|skipped| name == *skipped) {
                stamp(root, &entry.path(), hash, seen)?;
            }
            continue;
        }
        let path = entry.path();
        feed(
            hash,
            &path.strip_prefix(root).ok()?.to_string_lossy(),
            &meta,
        );
    }
    Some(())
}

/// Feeds `hash` the name, size and modification time of one file.
fn feed(hash: &mut Hasher, name: &str, meta: &fs::Metadata) {
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    hash.update(name.as_bytes());
    hash.update([0]);
    hash.update(meta.len().to_le_bytes());
    hash.update(modified.to_le_bytes());
}
