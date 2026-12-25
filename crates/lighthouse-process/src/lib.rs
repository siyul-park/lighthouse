//! Running an external program under a time limit and an output cap, inside
//! an OS sandbox. The program leads its own process group on unix, so a
//! timeout takes everything it started down with it.
//!
//! Every program Lighthouse starts through [`run`] is sandboxed, and every
//! caller says how ([`Sandbox`]). Not covered: the long-lived plugin
//! processes of `lighthouse-rpc` (Lighthouse's own binaries), the version
//! control calls of `lighthouse-session`, and test support.

mod copy;
mod launch;
mod program;
mod sandbox;
#[cfg(test)]
mod tests;

pub use copy::{clone_file, copy_project};
pub use program::{
    Environment, Home, INHERITED, Job, PERSONAL, context, expand, expand_value, plugin_env_problem,
    referenced, variables,
};
pub use sandbox::{
    Alias, Bridge, DENIED, Denied, Plan, Policy, Profile, Proxy, Sandbox, Simulation, allows,
};
/// Whether sandboxed programs can run on this machine, and if not, why.
pub use sandbox::{
    available as sandbox_available, bridge, bridge_on, bwrap_argv, check_host, check_write,
    is_project_secret, seatbelt_profile, secrets, simulate_unavailable,
};

use launch::{Running, start};
use sandbox::{Started, ended, runnable, wrap};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
    process::Child,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

/// How often a running program is looked at.
const POLL: Duration = Duration::from_millis(10);
/// How long the output of a program that has exited is waited for.
const DRAIN: Duration = GRACE;

/// What a program may print on each of stdout and stderr.
const MAX_OUTPUT: usize = 1 << 20;
/// The longest line of stdout a [`Lines`] receives; a longer one is dropped,
/// and the run is [`Ran::truncated`].
const MAX_LINE: usize = 8 << 20;
/// How long a program that was asked to stop may take to do so before it is
/// killed, unless the caller says otherwise.
pub const GRACE: Duration = Duration::from_secs(2);

/// Receives each line a program prints on stdout, without its line break, as
/// it is printed, on the thread that reads the pipe.
pub type Lines = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// What a finished program left behind.
#[derive(Debug)]
pub struct Ran {
    pub success: bool,
    /// The exit code; `None` when a signal ended the program.
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// More was printed than `max_output` keeps (or, when the lines went to a
    /// [`Lines`], a line was longer than `MAX_LINE`), or a pipe was not read
    /// to its end: what was kept is not everything the program said.
    pub truncated: bool,
}

/// What to run and how: no shell, `dir` as the working directory, `stdin` on
/// its input, and the limits it lives under.
pub struct Invocation<'a> {
    pub argv: &'a [String],
    pub dir: &'a Path,
    pub stdin: &'a [u8],
    /// With `Some`, the environment is cleared to exactly these variables;
    /// with `None`, the program inherits ours.
    pub env: Option<&'a [(String, String)]>,
    pub limit: Duration,
    /// How long a program that was asked to stop (SIGTERM) may take to do so
    /// before it is killed.
    pub grace: Duration,
    /// The most each of stdout and stderr keeps; the rest is read and dropped.
    pub max_output: usize,
    /// What the program may touch. A sandbox that cannot be had is an error,
    /// never a program run without one.
    pub sandbox: Sandbox<'a>,
}

/// A reader thread and what it collects.
struct Captured {
    kept: Arc<Kept>,
    reader: thread::JoinHandle<()>,
}

/// What a reader thread has collected so far.
#[derive(Default)]
struct Kept {
    bytes: Mutex<Vec<u8>>,
    cut: AtomicBool,
}

impl Captured {
    /// What was read, waiting a moment for the reader to reach the end of a
    /// pipe that was closed; a pipe something still holds open does not hold
    /// the run up.
    fn finish(self) -> (Vec<u8>, bool) {
        let waited = Instant::now();
        while !self.reader.is_finished() && waited.elapsed() < DRAIN {
            thread::sleep(POLL);
        }
        let bytes = self
            .kept
            .bytes
            .lock()
            .map(|b| b.clone())
            .unwrap_or_default();
        // A reader still running after the drain has not seen the end of the
        // output either.
        let cut = self.kept.cut.load(Ordering::Relaxed) || !self.reader.is_finished();
        (bytes, cut)
    }
}

/// The line being read from the chunks of a pipe.
#[derive(Default)]
struct LineBuffer {
    line: Vec<u8>,
    /// The line passed [`MAX_LINE`]: the rest of it is skipped.
    dropping: bool,
}

impl LineBuffer {
    /// Takes a chunk and hands `lines` each line it ends; says whether a line
    /// passed the limit.
    fn push(&mut self, chunk: &[u8], lines: &Lines) -> bool {
        let mut passed = false;
        for piece in chunk.split_inclusive(|b| *b == b'\n') {
            passed |= self.take(piece.strip_suffix(b"\n").unwrap_or(piece));
            if piece.ends_with(b"\n") {
                self.end(lines);
            }
        }
        passed
    }

    /// Adds `body` to the line; true when that makes the line too long.
    fn take(&mut self, body: &[u8]) -> bool {
        if self.dropping {
            return false;
        }
        if self.line.len() + body.len() > MAX_LINE {
            self.dropping = true;
            self.line.clear();
            return true;
        }
        self.line.extend_from_slice(body);
        false
    }

    fn end(&mut self, lines: &Lines) {
        if !self.dropping {
            lines(&self.line);
        }
        self.line.clear();
        self.dropping = false;
    }

    /// Hands over a last line that has no line break.
    fn finish(&mut self, lines: &Lines) {
        if !self.dropping && !self.line.is_empty() {
            self.end(lines);
        }
    }
}

/// Runs the program of `invocation`. When it outlives `limit` its process group
/// gets SIGTERM, then SIGKILL after `grace`; that is an error.
pub fn run(invocation: &Invocation) -> Result<Ran, String> {
    run_with(invocation, None)
}

/// Runs the program like [`run`], but hands each line of its stdout to `lines`
/// as it is printed instead of keeping it: stdout of the result is empty, so
/// a program whose output is a long stream of events is read all the way
/// through, whatever its size.
pub fn run_lines(invocation: &Invocation, lines: Lines) -> Result<Ran, String> {
    run_with(invocation, Some(lines))
}

/// The files `program` names, in the order they would be tried: the file at
/// its path from `dir` when it holds a `/`, else the file of that name in each
/// directory of `path`, a `PATH`.
pub fn which<'a>(
    program: &'a str,
    dir: &Path,
    path: Option<&'a OsStr>,
) -> impl Iterator<Item = PathBuf> + use<'a> {
    let written = program.contains('/').then(|| dir.join(program));
    let searched = (path.filter(|_| written.is_none()).into_iter())
        .flat_map(std::env::split_paths)
        .map(move |place| place.join(program));
    written
        .into_iter()
        .chain(searched)
        .filter(|file| file.is_file())
}

/// Kills a program that is still running together with its process group,
/// then collects it. A program that already exited is only collected: its
/// group id may have been reused.
pub fn reap(child: &mut Child) {
    reap_running(child);
}

fn reap_running(child: &mut dyn Running) {
    if !matches!(child.try_wait(), Ok(None)) {
        let _ = child.wait();
        return;
    }
    signal_group(child, true);
    let _ = child.kill();
    let _ = child.wait();
}

fn run_with(invocation: &Invocation, lines: Option<Lines>) -> Result<Ran, String> {
    let program = invocation.argv.first().ok_or("no program")?;
    let sandboxed = match invocation.sandbox {
        Sandbox::On(profile) => Some(Started::new(profile, invocation.argv, invocation.dir)?),
        Sandbox::Off => None,
    };
    if sandboxed.is_some() && !runnable(program, invocation.dir, invocation.env) {
        return Err(format!(
            "cannot start `{program}`: No such file or directory (os error 2)"
        ));
    }
    let argv = sandboxed.as_ref().map_or_else(
        || invocation.argv.to_vec(),
        |s| wrap(&s.plan, invocation.argv),
    );
    let mut env: BTreeMap<_, _> = match invocation.env {
        Some(env) => env.iter().map(|(k, v)| (k.into(), v.into())).collect(),
        None => std::env::vars_os().collect(),
    };
    if let Some(sandboxed) = &sandboxed {
        env.extend(
            sandboxed
                .env()
                .into_iter()
                .map(|(k, v)| (k.into(), v.into())),
        );
    }
    let (mut child, pipes) = start(
        &argv,
        invocation.dir,
        &env,
        sandboxed.is_some() && cfg!(target_os = "macos"),
    )
    .map_err(|e| format!("cannot start `{program}`: {e}"))?;
    let mut input = pipes.stdin;
    let payload = invocation.stdin.to_vec();
    let writer = thread::spawn(move || {
        let _ = input.write_all(&payload);
    });
    let stdout = match lines {
        Some(lines) => capture_lines(pipes.stdout, lines),
        None => capture(pipes.stdout, invocation.max_output),
    };
    let stderr = capture(pipes.stderr, invocation.max_output);
    let started = Instant::now();
    // Looked at often at first: most programs are short.
    let mut pause = Duration::from_millis(1);
    let status = loop {
        match exited(&mut *child) {
            Ok(Some(())) => {
                // The leader has exited but is not yet collected, so its group
                // id is still ours: take down whatever it left running before
                // collecting it, so a daemon holding the pipes cannot hang the
                // run.
                signal_group(&*child, true);
                match child.wait() {
                    Ok(status) => break status,
                    Err(e) => return Err(e.to_string()),
                }
            }
            Ok(None) if started.elapsed() >= invocation.limit => {
                stop(&mut *child, invocation.grace);
                return Err(format!("timed out after {}s", invocation.limit.as_secs()));
            }
            Ok(None) => {
                thread::sleep(pause);
                pause = POLL.min(pause * 2);
            }
            Err(e) => {
                reap_running(&mut *child);
                return Err(e.to_string());
            }
        }
    };
    let _ = writer.join();
    let (stdout, cut_out) = stdout.finish();
    let (mut stderr, cut_err) = stderr.finish();
    if let Some(sandboxed) = &sandboxed {
        stderr.extend(refusals(&sandboxed.blocked()));
    }
    let code = if sandboxed.is_some() {
        ended(status.code())
    } else {
        status.code()
    };
    Ok(Ran {
        success: status.success(),
        code,
        stdout,
        stderr,
        truncated: cut_out || cut_err,
    })
}

/// The note that tells why a request of a sandboxed program failed: the hosts
/// the proxy refused.
fn refusals(hosts: &[String]) -> Vec<u8> {
    if hosts.is_empty() {
        return Vec::new();
    }
    format!(
        "lighthouse sandbox: refused network access to {}\n",
        hosts.join(", ")
    )
    .into_bytes()
}

/// Asks the program's process group to stop, then kills the whole group after
/// `grace` whether or not the leader obeyed, and collects the leader.
fn stop(child: &mut dyn Running, grace: Duration) {
    signal_group(child, false);
    let asked = Instant::now();
    while asked.elapsed() < grace {
        if matches!(exited(child), Ok(Some(()))) {
            break;
        }
        thread::sleep(POLL);
    }
    // Whether or not the leader obeyed, what it left running is killed. A
    // leader that exited is not collected yet, so the group id is still ours.
    signal_group(child, true);
    reap_running(child);
}

/// Signals the process group the program led: SIGKILL when `kill`, else
/// SIGTERM.
fn signal_group(child: &dyn Running, kill: bool) {
    #[cfg(unix)]
    if let Ok(pid) = i32::try_from(child.id()) {
        let signal = if kill { libc::SIGKILL } else { libc::SIGTERM };
        // SAFETY: killpg only signals the group made at spawn.
        unsafe {
            libc::killpg(pid, signal);
        }
    }
    #[cfg(not(unix))]
    let _ = (child, kill);
}

/// Whether the program has exited, without collecting it: its process group
/// stays ours until it is waited for.
fn exited(child: &mut dyn Running) -> std::io::Result<Option<()>> {
    #[cfg(unix)]
    {
        let pid: libc::id_t = child.id();
        // SAFETY: an all-zero siginfo_t is a valid value for waitid to fill.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: waitid reads the pid and writes only `info`; WNOWAIT leaves
        // the child waitable.
        let status = unsafe {
            libc::waitid(
                libc::P_PID,
                pid,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if status != 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: after a successful waitid, si_pid says whether a child changed state.
        let changed = unsafe { info.si_pid() } != 0;
        Ok(changed.then_some(()))
    }
    #[cfg(not(unix))]
    {
        child.try_wait().map(|s| s.map(drop))
    }
}

/// Reads the pipe a line at a time into `lines`; a line longer than
/// [`MAX_LINE`] is read to its end and dropped.
fn capture_lines(pipe: impl Read + Send + 'static, lines: Lines) -> Captured {
    captured(move |kept| {
        let mut buffer = LineBuffer::default();
        drain(pipe, &kept.cut, |chunk| {
            if buffer.push(chunk, &lines) {
                kept.cut.store(true, Ordering::Relaxed);
            }
        });
        buffer.finish(&lines);
    })
}

fn capture(pipe: impl Read + Send + 'static, max: usize) -> Captured {
    captured(move |kept| {
        drain(pipe, &kept.cut, |chunk| {
            if let Ok(mut bytes) = kept.bytes.lock() {
                let room = max.saturating_sub(bytes.len());
                if chunk.len() > room {
                    kept.cut.store(true, Ordering::Relaxed);
                }
                bytes.extend_from_slice(&chunk[..chunk.len().min(room)]);
            }
        });
    })
}

/// Runs `read` on a thread over what it keeps.
fn captured(read: impl FnOnce(&Kept) + Send + 'static) -> Captured {
    let kept = Arc::<Kept>::default();
    let shared = Arc::clone(&kept);
    let reader = thread::spawn(move || read(&shared));
    Captured { kept, reader }
}

/// Hands `chunk` each piece the pipe gives, to its end. An interrupted read is
/// tried again; any other failure ends the output there and sets `cut`.
fn drain(mut pipe: impl Read, cut: &AtomicBool, mut chunk: impl FnMut(&[u8])) {
    let mut read = [0u8; 8192];
    loop {
        match pipe.read(&mut read) {
            Ok(0) => break,
            Ok(n) => chunk(&read[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return cut.store(true, Ordering::Relaxed),
        }
    }
}
