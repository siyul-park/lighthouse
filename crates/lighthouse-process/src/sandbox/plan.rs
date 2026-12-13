//! What a backend is told: the paths of a profile as they are on disk.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use super::Profile;

/// A [`Profile`] resolved against the disk: canonical paths, only those that
/// exist, and the route to the proxy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    /// Where the program may write.
    pub writes: Vec<PathBuf>,
    /// What the program may not read.
    pub deny: Vec<Denied>,
    /// The loopback port the proxy is reached on; none when the program may
    /// reach nothing.
    pub port: Option<u16>,
    /// Set where the program lives in a namespace of its own.
    pub bridge: Option<Bridge>,
    /// Directories the program sees empty: where other programs of the user
    /// leave their sockets (`/run` and `/tmp`). What the run needs below them
    /// is bound again after the mask.
    pub mask: Vec<PathBuf>,
    /// What the program may read below a masked directory, as it may on a
    /// host without the mask: its working directory, the project, the home,
    /// and the regular files its command line names (a script it runs). Only
    /// what nothing writable covers already; never a directory of sockets
    /// that is not one of these.
    pub reads: Vec<PathBuf>,
    /// The paths of the command line below a masked directory that lead to a
    /// file of `reads` through a symlink: the file is bound at the path as
    /// written too, so that the program opens what it was told to.
    pub aliases: Vec<Alias>,
}

/// A file of [`Plan::reads`] seen at another path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    /// The canonical file.
    pub target: PathBuf,
    /// The path the command line names it by.
    pub path: PathBuf,
}

impl Plan {
    /// The plan of `profile` for a run of `argv` in `dir` whose temporary
    /// directory is `tmp`. A path to write that cannot be made is left out:
    /// the program gets less access, never more.
    pub(super) fn of(
        profile: &Profile,
        argv: &[String],
        tmp: &Path,
        dir: &Path,
        port: Option<u16>,
    ) -> Result<Self, String> {
        let writes: Vec<PathBuf> = profile.writes.iter().filter_map(|w| prepared(w)).collect();
        let mask: Vec<PathBuf> = ["/run", "/var/run", "/tmp"]
            .into_iter()
            .map(PathBuf::from)
            .filter(|place| place.is_dir() && !place.is_symlink())
            .collect();
        let home = env::var_os("HOME").map(PathBuf::from);
        let dirs = [dir]
            .into_iter()
            .chain(profile.reads.iter().map(PathBuf::as_path))
            .chain(home.as_deref());
        let agent = env::var_os("SSH_AUTH_SOCK")
            .map(PathBuf::from)
            .and_then(|socket| socket.parent().map(Path::to_owned));
        let deny: Vec<Denied> = profile
            .deny
            .iter()
            .chain(&agent)
            .filter_map(|path| hidden(path))
            .collect();
        let scripts = scripts(argv, &deny);
        let wanted: Vec<PathBuf> = dirs
            .filter_map(|path| path.canonicalize().ok())
            .chain(scripts.iter().map(|script| script.target.clone()))
            .collect();
        let reads = exposed(&wanted, &writes, &mask);
        let aliases = aliased(scripts, &reads, &writes, &mask);
        let writes = prepared(tmp).into_iter().chain(writes).collect();
        let bridge = if cfg!(target_os = "linux") && port.is_some() {
            let exe = env::current_exe().map_err(|e| format!("no bridge executable: {e}"))?;
            Some(Bridge {
                exe,
                socket: tmp.join("proxy.sock"),
            })
        } else {
            None
        };
        Ok(Self {
            writes,
            deny,
            port,
            bridge,
            mask,
            reads,
            aliases,
        })
    }
}

/// How a program in a namespace without a network reaches the proxy: the
/// executable that forwards a local port to the proxy's socket, and the socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bridge {
    pub exe: PathBuf,
    pub socket: PathBuf,
}

/// A path a sandboxed program may not read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Denied {
    pub path: PathBuf,
    /// A directory is hidden as a whole; a file is hidden on its own.
    pub dir: bool,
}

/// The paths of `wanted` to read again: those a mask covers and nothing the
/// program may write does, once each.
fn exposed(wanted: &[PathBuf], writes: &[PathBuf], mask: &[PathBuf]) -> Vec<PathBuf> {
    let mut reads: Vec<PathBuf> = Vec::new();
    for path in wanted {
        if hidden_by(path, mask, writes) && !reads.contains(path) {
            reads.push(path.clone());
        }
    }
    reads
}

/// The `scripts` named by a path other than their own that a mask hides and
/// nothing bound already shows: the symlink the program would follow is not
/// there under the mask.
fn aliased(
    scripts: Vec<Alias>,
    reads: &[PathBuf],
    writes: &[PathBuf],
    mask: &[PathBuf],
) -> Vec<Alias> {
    let shown: Vec<PathBuf> = reads.iter().chain(writes).cloned().collect();
    let mut aliases: Vec<Alias> = Vec::new();
    for alias in scripts {
        if alias.path != alias.target
            && hidden_by(&alias.path, mask, &shown)
            && !aliases.contains(&alias)
        {
            aliases.push(alias);
        }
    }
    aliases
}

/// Whether a place of `mask` covers `path` and none of `shown` does.
fn hidden_by(path: &Path, mask: &[PathBuf], shown: &[PathBuf]) -> bool {
    mask.iter().any(|place| path.starts_with(place))
        && !shown.iter().any(|place| path.starts_with(place))
}

/// The files `argv` names to run or read, each with the path it is named by,
/// but for those `deny` hides: a secret is not read through a path of the
/// command line, as it is not read at its own. (A file bound at its own path
/// is covered by the denials mounted after it; one bound at another path, an
/// alias, is not, so this is what keeps it out.)
fn scripts(argv: &[String], deny: &[Denied]) -> Vec<Alias> {
    argv.iter()
        .filter_map(|arg| {
            let path = PathBuf::from(arg);
            script(&path).map(|target| Alias { target, path })
        })
        .filter(|alias| !deny.iter().any(|d| alias.target.starts_with(&d.path)))
        .collect()
}

/// The canonical path of `arg` when it is the absolute path of a regular file:
/// a file a command line names to run or read. Not a directory, which may hold
/// sockets, and not a socket, which a read-only bind leaves open to `connect`.
/// The canonical path is the one judged, so what is bound is what was judged.
fn script(arg: &Path) -> Option<PathBuf> {
    if !arg.is_absolute() {
        return None;
    }
    let target = arg.canonicalize().ok()?;
    fs::symlink_metadata(&target)
        .is_ok_and(|meta| meta.is_file())
        .then_some(target)
}

/// The canonical `path`, made when it is not there yet.
fn prepared(path: &Path) -> Option<PathBuf> {
    fs::create_dir_all(path).ok()?;
    path.canonicalize().ok()
}

/// `path` as a denial, when something is there to hide.
fn hidden(path: &Path) -> Option<Denied> {
    let path = path.canonicalize().ok()?;
    Some(Denied {
        dir: path.is_dir(),
        path,
    })
}

#[cfg(test)]
mod tests;
