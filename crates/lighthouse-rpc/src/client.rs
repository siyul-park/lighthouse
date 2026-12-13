use std::{
    collections::VecDeque,
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use lighthouse_protocol as wire;
use lighthouse_protocol::{Id, Message, read_message, write_message};
use serde::{Serialize, de::DeserializeOwned};

use crate::Found;

/// Most recent stderr lines kept, and the bytes kept of each.
const STDERR_LINES: usize = 50;
const STDERR_LINE_BYTES: usize = 2048;
/// Responses buffered between the reader thread and the caller.
const EVENT_QUEUE: usize = 16;
const EXIT_GRACE: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(10);
/// The most a plugin that is gone is waited for to close its stderr. It ends
/// when the pipe does, which is as soon as the process group is dead; this
/// only keeps a process of another group that holds the pipe open from hanging
/// the call.
const STDERR_HANG_GUARD: Duration = Duration::from_secs(5);

/// Why a call failed: the plugin answered with an error and stays usable, or
/// the stream is broken and the plugin is gone.
enum Failure {
    Rejected(String),
    Broken(String),
}

#[derive(Default)]
struct Stderr {
    lines: VecDeque<String>,
    dropped: usize,
    /// The plugin closed its stderr: no line is still to come.
    ended: bool,
}

/// A plugin process spoken to over stdio. Calls are serialized; once the
/// process crashes, times out or sends something malformed its whole process
/// group is killed and every later call fails with the original reason. The
/// process of a client made by [`lazy`](Self::lazy) starts at its first call.
pub(crate) struct Client {
    plugin: String,
    timeout: Duration,
    session: Mutex<Slot>,
    stderr: Arc<Captured>,
    /// What starts the process again, once the host holds its answer to
    /// `initialize`.
    restart: Option<Idle>,
}

/// Where the process of a client stands.
enum Slot {
    /// Not started yet: what starting it needs.
    Idle(Box<Idle>),
    Up(Session),
    /// Gone, or never came up, and why.
    Down(String),
}

/// What starts a process that was put off, and what it must answer.
#[derive(Clone)]
struct Idle {
    found: Found,
    cwd: PathBuf,
    env: Vec<(String, String)>,
    params: wire::InitializeParams,
    /// The answer the host already holds, from an earlier start.
    expected: wire::InitializeResult,
}

impl Client {
    pub(crate) fn spawn(
        found: &Found,
        cwd: &Path,
        timeout: Duration,
        env: &[(String, String)],
    ) -> Result<Self, String> {
        let stderr = Arc::new(Captured::default());
        let session = launch(found, cwd, env, &stderr)?;
        Ok(Self {
            plugin: found.id().to_owned(),
            timeout,
            session: Mutex::new(Slot::Up(session)),
            stderr,
            restart: None,
        })
    }

    /// The client that can start its process again as `params` and `expected`
    /// say: what [`revive`](Self::revive) needs of a client that started at
    /// once.
    pub(crate) fn restartable(
        &mut self,
        found: &Found,
        cwd: &Path,
        env: &[(String, String)],
        (params, expected): (wire::InitializeParams, wire::InitializeResult),
    ) {
        self.restart = Some(Idle {
            found: found.clone(),
            cwd: cwd.to_owned(),
            env: env.to_vec(),
            params,
            expected,
        });
    }

    /// Makes a plugin that is gone start again at its next call. One that is
    /// up, or waiting for its first call, is left as it is.
    pub(crate) fn revive(&self) {
        let Some(restart) = &self.restart else { return };
        if let Ok(mut slot) = self.session.lock()
            && matches!(*slot, Slot::Down(_))
        {
            *slot = Slot::Idle(Box::new(restart.clone()));
        }
    }

    /// A client whose process starts at the first call, and answers
    /// `initialize` as `expected` says it did when the host last asked.
    pub(crate) fn lazy(
        found: &Found,
        cwd: &Path,
        timeout: Duration,
        env: &[(String, String)],
        params: wire::InitializeParams,
        expected: wire::InitializeResult,
    ) -> Self {
        let idle = Idle {
            found: found.clone(),
            cwd: cwd.to_owned(),
            env: env.to_vec(),
            params,
            expected,
        };
        Self {
            plugin: found.id().to_owned(),
            timeout,
            session: Mutex::new(Slot::Idle(Box::new(idle.clone()))),
            stderr: Arc::new(Captured::default()),
            restart: Some(idle),
        }
    }

    /// The id of the plugin this client speaks to.
    pub(crate) fn plugin(&self) -> &str {
        &self.plugin
    }

    /// Sends a request and waits for its response. The `Err` side is a reason
    /// the plugin is unusable or refused, already prefixed with its id.
    pub(crate) fn call<P: Serialize, R: DeserializeOwned>(
        &self,
        method: &str,
        params: P,
    ) -> Result<R, String> {
        let mut guard = self
            .session
            .lock()
            .map_err(|_| "client poisoned".to_owned())?;
        if matches!(*guard, Slot::Idle(_))
            && let Slot::Idle(idle) = std::mem::replace(&mut *guard, Slot::Down(String::new()))
        {
            *guard = match self.bring_up(&idle) {
                Ok(session) => Slot::Up(session),
                Err(reason) => Slot::Down(reason),
            };
        }
        let session = match &mut *guard {
            Slot::Up(session) => session,
            Slot::Down(reason) => return Err(reason.clone()),
            Slot::Idle(_) => return Err(self.say("did not start")),
        };
        match self.exchange(session, method, params) {
            Ok(result) => Ok(result),
            Err(Failure::Rejected(reason)) => Err(reason),
            Err(Failure::Broken(reason)) => {
                if let Slot::Up(mut dead) =
                    std::mem::replace(&mut *guard, Slot::Down(reason.clone()))
                {
                    lighthouse_process::reap(&mut dead.child);
                }
                // The session guard is held while it waits: the plugin is gone
                // and every later call fails with `reason` without using it.
                self.await_stderr();
                Err(reason)
            }
        }
    }

    /// Starts the process of an idle client and has it answer `initialize`.
    fn bring_up(&self, idle: &Idle) -> Result<Session, String> {
        let mut session = launch(&idle.found, &idle.cwd, &idle.env, &self.stderr)?;
        let answered = self.exchange::<_, wire::InitializeResult>(
            &mut session,
            wire::INITIALIZE,
            idle.params.clone(),
        );
        let reason = match answered {
            Ok(answer) if answer == idle.expected => return Ok(session),
            Ok(_) => self.say(
                "answers `initialize` differently than when it was cached; delete the cache \
                 directory and run again",
            ),
            Err(Failure::Rejected(reason) | Failure::Broken(reason)) => reason,
        };
        lighthouse_process::reap(&mut session.child);
        Err(reason)
    }

    fn exchange<P: Serialize, R: DeserializeOwned>(
        &self,
        session: &mut Session,
        method: &str,
        params: P,
    ) -> Result<R, Failure> {
        let id = session.next_id;
        session.next_id += 1;
        let request = Message::request(id, method, params)
            .map_err(|e| Failure::Rejected(self.say(&e.to_string())))?;
        let mut frame = Vec::new();
        write_message(&mut frame, &request)
            .map_err(|e| Failure::Rejected(self.say(&e.to_string())))?;
        let deadline = Instant::now() + self.timeout;
        if session.writer.send(frame).is_err() {
            let note = self.exit_note(session);
            return Err(self.broken(&format!("cannot send `{method}`{note}")));
        }
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match session.events.recv_timeout(left) {
                Ok(Event::Response(message)) if message.id == Some(Id::Number(id)) => {
                    return match message.into_result::<R>() {
                        Ok(Ok(result)) => Ok(result),
                        Ok(Err(e)) => {
                            // The error body of the API behind the plugin, if it sent one.
                            let body = e.data.map_or_else(String::new, |data| format!(": {data}"));
                            Err(Failure::Rejected(self.say(&format!(
                                "rejected `{method}` ({}): {}{body}",
                                e.code, e.message
                            ))))
                        }
                        Err(e) => {
                            Err(self.broken(&format!("sent a malformed `{method}` result: {e}")))
                        }
                    };
                }
                Ok(Event::Response(_)) => {}
                Ok(Event::Closed(reason)) => {
                    let note = self.exit_note(session);
                    return Err(self.broken(&format!("{reason}{note}")));
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(self.broken(&format!(
                        "timed out after {}s waiting for `{method}` (a cold build cache or a \
                         large project can need longer; raise `timeout` in the plugin entry)",
                        self.timeout.as_secs()
                    )));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.broken("closed its output"));
                }
            }
        }
    }

    fn broken(&self, reason: &str) -> Failure {
        Failure::Broken(self.say(reason))
    }

    fn say(&self, reason: &str) -> String {
        format!("plugin `{}` {reason}", self.plugin)
    }

    fn exit_note(&self, session: &mut Session) -> String {
        wait_exit(&mut session.child, EXIT_GRACE)
            .map(|status| format!(" ({status})"))
            .unwrap_or_default()
    }

    /// Waits until a plugin that is gone has closed its stderr, so that the
    /// lines it wrote last, which explain it, are in the notices.
    fn await_stderr(&self) {
        let (state, ended) = &*self.stderr;
        if let Ok(state) = state.lock() {
            drop(ended.wait_timeout_while(state, STDERR_HANG_GUARD, |state| !state.ended));
        }
    }

    /// The most recent stderr lines since the last call, as notices, with a
    /// count of what the bounded buffer dropped.
    pub(crate) fn drain_stderr(&self) -> Vec<String> {
        let taken = self
            .stderr
            .0
            .lock()
            .map(|mut s| Stderr {
                lines: std::mem::take(&mut s.lines),
                dropped: std::mem::take(&mut s.dropped),
                ended: s.ended,
            })
            .unwrap_or_default();
        let mut notices = Vec::new();
        if taken.dropped > 0 {
            notices.push(format!(
                "plugin `{}` stderr: {} earlier line(s) dropped",
                self.plugin, taken.dropped
            ));
        }
        notices.extend(
            taken
                .lines
                .iter()
                .map(|line| format!("plugin `{}` stderr: {line}", self.plugin)),
        );
        notices
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let Ok(Slot::Up(session)) = self.session.get_mut() else {
            return;
        };
        let shutdown = Message::request(session.next_id, lighthouse_protocol::SHUTDOWN, ());
        for message in shutdown
            .into_iter()
            .chain([Message::notification(lighthouse_protocol::EXIT)])
        {
            let mut frame = Vec::new();
            if write_message(&mut frame, &message).is_ok() {
                let _ = session.writer.send(frame);
            }
        }
        wait_exit(&mut session.child, EXIT_GRACE);
        lighthouse_process::reap(&mut session.child);
    }
}

/// What a plugin wrote to stderr, and the signal that it wrote all of it.
type Captured = (Mutex<Stderr>, Condvar);

struct Session {
    child: Child,
    /// Frames for the writer thread, so a plugin that stops reading cannot
    /// block the caller past its deadline.
    writer: Sender<Vec<u8>>,
    events: Receiver<Event>,
    next_id: i64,
}

enum Event {
    Response(Message),
    Closed(String),
}

/// The exit status of `child`, waiting up to `grace` for it to exit; `None`
/// when it is still running then or cannot be asked.
fn wait_exit(child: &mut Child, grace: Duration) -> Option<ExitStatus> {
    let deadline = Instant::now() + grace;
    loop {
        match child.try_wait() {
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            Ok(status) => return status,
            Err(_) => return None,
        }
    }
}

/// Starts the process of the plugin `found` in `cwd`, with threads that feed
/// its stdin, read its stdout and collect its stderr into `stderr`.
fn launch(
    found: &Found,
    cwd: &Path,
    env: &[(String, String)],
    stderr: &Arc<Captured>,
) -> Result<Session, String> {
    let command = found
        .command_path()
        .ok_or("a bundled plugin has no process to start")?;
    let mut process = Command::new(&command);
    process
        .args(found.args())
        .current_dir(cwd)
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut process, 0);
    let mut child = process
        .spawn()
        .map_err(|e| format!("cannot start `{}`: {e}", command.display()))?;
    let stdin = child.stdin.take().ok_or("no stdin")?;
    let stdout = child.stdout.take().ok_or("no stdout")?;
    let stderr_pipe = child.stderr.take().ok_or("no stderr")?;

    let writer = spawn_writer(stdin);
    let events = spawn_reader(stdout);

    // A process started again shares the stderr of the one before it, which
    // ended; this one's lines are still to come.
    if let Ok(mut state) = stderr.0.lock() {
        state.ended = false;
    }
    let sink = Arc::clone(stderr);
    thread::spawn(move || {
        collect_stderr(BufReader::new(stderr_pipe), &sink.0);
        if let Ok(mut state) = sink.0.lock() {
            state.ended = true;
        }
        sink.1.notify_all();
    });

    Ok(Session {
        child,
        writer,
        events,
        next_id: 1,
    })
}

/// Writes frames to the plugin on its own thread, so a plugin that stops
/// reading cannot block the caller past its deadline.
fn spawn_writer(mut stdin: impl Write + Send + 'static) -> Sender<Vec<u8>> {
    let (writer, frames) = mpsc::channel::<Vec<u8>>();
    thread::spawn(move || {
        for frame in frames {
            if stdin
                .write_all(&frame)
                .and_then(|()| stdin.flush())
                .is_err()
            {
                break;
            }
        }
    });
    writer
}

/// Forwards the plugin's responses; the last event is `Closed` once its output ends or breaks.
fn spawn_reader(stdout: impl Read + Send + 'static) -> Receiver<Event> {
    let (tx, events) = mpsc::sync_channel(EVENT_QUEUE);
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let event = match read_message(&mut reader) {
                Ok(Some(m)) if m.method.is_none() && m.id.is_some() => Event::Response(m),
                Ok(Some(_)) => continue,
                Ok(None) => Event::Closed("closed its output".to_owned()),
                Err(e) => Event::Closed(e.to_string()),
            };
            let last = matches!(event, Event::Closed(_));
            if tx.send(event).is_err() || last {
                break;
            }
        }
    });
    events
}

/// Keeps the last lines, each cut to a byte limit; reads never buffer more
/// than one limited line.
fn collect_stderr(mut reader: impl BufRead, sink: &Mutex<Stderr>) {
    loop {
        let mut line = Vec::new();
        let read = (&mut reader)
            .take(STDERR_LINE_BYTES as u64 + 1)
            .read_until(b'\n', &mut line);
        if !matches!(read, Ok(n) if n > 0) {
            return;
        }
        let complete = line.ends_with(b"\n");
        if !complete {
            line.truncate(STDERR_LINE_BYTES);
            discard_line(&mut reader);
        }
        let mut text = String::from_utf8_lossy(&line).trim_end().to_owned();
        if !complete {
            text.push_str(" ...");
        }
        let Ok(mut sink) = sink.lock() else { return };
        sink.lines.push_back(text);
        if sink.lines.len() > STDERR_LINES {
            sink.lines.pop_front();
            sink.dropped += 1;
        }
    }
}

fn discard_line(reader: &mut impl BufRead) {
    let mut scrap = Vec::new();
    loop {
        scrap.clear();
        match reader.take(8192).read_until(b'\n', &mut scrap) {
            Ok(n) if n > 0 && !scrap.ends_with(b"\n") => {}
            _ => return,
        }
    }
}
