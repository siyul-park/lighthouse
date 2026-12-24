//! What tells one build of a plugin from another. Everything that keeps or
//! watches what a plugin answers keys it by this.

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use lighthouse_process::which;
use lighthouse_protocol as wire;
use lighthouse_protocol::hash::{self, Hasher};

use crate::Found;

/// Entries of the plugin directory that identify a build; a directory with
/// more is not read further.
const MAX_ENTRIES: usize = 20_000;
/// Directories of a plugin that never change what it answers.
const SKIPPED: [&str; 3] = ["__pycache__", "rules", ".git"];

impl Found {
    /// A stamp that changes with the program the plugin runs as `env` adds to
    /// its process would find it (and with the file a link to it leads to),
    /// the files beside its manifest (a plugin that is a script runs files
    /// other than the one it is started by), the files of `root` its arguments
    /// name, its manifest version and the protocol and host that read its
    /// answers. `None` when the build cannot be identified: no program or one
    /// that cannot be read, a directory too large to stamp. `None` is no
    /// stamp to compare: what such a plugin answered is not current.
    pub fn build_stamp(&self, root: &Path, env: &[(String, String)]) -> Option<String> {
        let mut hash = Hasher::new();
        let program = self.program(root, env)?;
        let linked = program.canonicalize().ok()?;
        feed(
            &mut hash,
            &linked.to_string_lossy(),
            &fs::metadata(&linked).ok()?,
        );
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

    /// The file that starting the plugin's command in `root` with `env` runs:
    /// a bare name is searched in the `PATH` the process is given.
    fn program(&self, root: &Path, env: &[(String, String)]) -> Option<PathBuf> {
        let command = self.command_path()?;
        let name = command.to_str()?;
        if name.contains('/') {
            return Some(command);
        }
        let given = env.iter().rev().find(|(name, _)| name == "PATH");
        let path = given.map_or_else(|| env::var_os("PATH"), |(_, path)| Some(path.into()));
        let file = which(name, root, path.as_deref()).next()?;
        // A relative entry of the `PATH` is one of the directory the process
        // starts in.
        Some(root.join(file))
    }
}

/// The identity of the answers of the process that `found` starts in `root`
/// with `env`: the build and the environment. `None` when the build cannot be
/// identified, so that nothing it answered may be read again.
pub(crate) fn identity(found: &Found, root: &Path, env: &[(String, String)]) -> Option<String> {
    let build = found.build_stamp(root, env)?;
    Some(hash::sha256(format!("{build}{env:?}").as_bytes()))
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
