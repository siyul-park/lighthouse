//! The server: accepts connections of its own user, runs one command at a
//! time, and ends after it has been idle for a while, or when told to.

use std::{
    io::{self, BufReader},
    net::Shutdown,
    os::unix::net::UnixStream,
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use lighthouse_protocol::{ErrorObject, INITIALIZE, SHUTDOWN, respond};
use serde::de::IgnoredAny;
use serde_json::Value;

use crate::serve::{
    peer::{self, permits},
    socket::Socket,
    wire::{Hello, Output, RUN, Run},
};

/// How often the server looks at whether it has been idle long enough.
const WATCH: Duration = Duration::from_millis(100);

/// What a server did until it ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Another server holds the socket of the project.
    Already,
    /// It was idle for its time, or told to shut down.
    Done,
}

/// What the connections of a server share.
struct Shared<'r, F> {
    hello: &'r Hello,
    run: &'r F,
    /// Commands run one at a time.
    serial: Mutex<()>,
    /// Connections that are in the middle of a command.
    running: AtomicUsize,
    stopping: AtomicBool,
    last: Mutex<Instant>,
}

/// A command in progress: the server does not count as idle while one is, and
/// its idle time starts when the last one ends, however it ends.
struct Running<'r> {
    running: &'r AtomicUsize,
    last: &'r Mutex<Instant>,
}

impl Drop for Running<'_> {
    fn drop(&mut self) {
        if let Ok(mut last) = self.last.lock() {
            *last = Instant::now();
        }
        self.running.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Serves the project at `socket`: answers a client that it is `hello`, and
/// each command it forwards with what `run` gives, or why `run` does not run
/// it. Ends when it has been idle for `idle` or a client tells it to shut
/// down. Once it is stopping, no connection gets another command run.
///
/// # Errors
///
/// The socket could not be claimed.
pub fn serve<F>(socket: &Path, idle: Duration, (hello, run): (&Hello, &F)) -> io::Result<Ended>
where
    F: Fn(&Run) -> Result<Output, String> + Sync,
{
    let Some(claimed) = Socket::claim(socket)? else {
        return Ok(Ended::Already);
    };
    let shared = Shared {
        hello,
        run,
        serial: Mutex::new(()),
        running: AtomicUsize::new(0),
        stopping: AtomicBool::new(false),
        last: Mutex::new(Instant::now()),
    };
    thread::scope(|scope| {
        scope.spawn(|| watch(&shared, &claimed, idle));
        for stream in claimed.listener().incoming() {
            if shared.stopping.load(Ordering::SeqCst) {
                break;
            }
            let Ok(stream) = stream else { continue };
            if peer::uid(&stream).is_ok_and(|uid| permits(uid, peer::own())) {
                scope.spawn(|| connection(&shared, &claimed, stream));
            }
        }
    });
    claimed.release();
    Ok(Ended::Done)
}

/// Ends the server when it has had no command for `idle`.
fn watch<F>(shared: &Shared<'_, F>, claimed: &Socket, idle: Duration) {
    while !shared.stopping.load(Ordering::SeqCst) {
        thread::sleep(WATCH);
        let quiet = shared.running.load(Ordering::SeqCst) == 0
            && shared.last.lock().is_ok_and(|last| last.elapsed() >= idle);
        if quiet {
            stop(shared, claimed);
        }
    }
}

/// Ends the server: the accepting loop is woken to see it.
fn stop<F>(shared: &Shared<'_, F>, claimed: &Socket) {
    shared.stopping.store(true, Ordering::SeqCst);
    let _ = UnixStream::connect(claimed.path());
    claimed.release();
}

/// Answers one client until it goes away or tells the server to shut down. How it did is not the
/// server's to report: a client that was not answered runs its command itself.
fn connection<F>(shared: &Shared<'_, F>, claimed: &Socket, stream: UnixStream)
where
    F: Fn(&Run) -> Result<Output, String>,
{
    let (Ok(reader), Ok(input)) = (stream.try_clone(), stream.try_clone()) else {
        return;
    };
    let _ = respond(
        BufReader::new(reader),
        stream,
        |method, request| match method {
            INITIALIZE => request.handle(|_: IgnoredAny| Ok(shared.hello)),
            RUN => request.handle(|run| command(shared, &run)),
            SHUTDOWN => {
                stop(shared, claimed);
                // Nothing more is read, so the connection ends once this is
                // answered, whether or not the client closes it.
                let _ = input.shutdown(Shutdown::Read);
                Ok(Value::Null)
            }
            _ => Err(ErrorObject::method_not_found("no such method")),
        },
    );
}

/// Runs one forwarded command, when no other runs and the server is not
/// stopping.
fn command<F>(shared: &Shared<'_, F>, run: &Run) -> Result<Output, ErrorObject>
where
    F: Fn(&Run) -> Result<Output, String>,
{
    shared.running.fetch_add(1, Ordering::SeqCst);
    let _running = Running {
        running: &shared.running,
        last: &shared.last,
    };
    let _turn = shared.serial.lock().unwrap_or_else(|e| e.into_inner());
    if shared.stopping.load(Ordering::SeqCst) {
        return Err(ErrorObject::method_not_found("the server is stopping"));
    }
    (shared.run)(run).map_err(ErrorObject::method_not_found)
}
