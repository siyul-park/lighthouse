use std::{collections::VecDeque, io};

use super::*;

/// A pipe that answers each read with the next step of its script, then ends.
struct Script(VecDeque<io::Result<&'static [u8]>>);

impl Read for Script {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        let Some(step) = self.0.pop_front() else {
            return Ok(0);
        };
        let chunk = step?;
        into[..chunk.len()].copy_from_slice(chunk);
        Ok(chunk.len())
    }
}

/// Two chunks with an interrupted read between them, then `end`.
fn script(end: Option<io::ErrorKind>) -> Script {
    let mut steps: VecDeque<io::Result<&'static [u8]>> = VecDeque::from([
        Ok(&b"one\n"[..]),
        Err(io::ErrorKind::Interrupted.into()),
        Ok(&b"two\n"[..]),
    ]);
    steps.extend(end.map(|kind| Err(kind.into())));
    Script(steps)
}

#[test]
fn a_read_that_fails_cuts_the_output_and_an_interrupted_one_does_not() {
    for (end, cut) in [(None, false), (Some(io::ErrorKind::Other), true)] {
        let kept = capture(script(end), MAX_OUTPUT).finish();

        assert_eq!(kept, (b"one\ntwo\n".to_vec(), cut), "{end:?}");
    }
}

#[test]
fn the_lines_read_before_a_failed_read_are_handed_over() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&seen);
    let lines: Lines = Arc::new(move |line: &[u8]| sink.lock().unwrap().push(line.to_vec()));

    let (_, cut) = capture_lines(script(Some(io::ErrorKind::Other)), lines).finish();

    assert_eq!(*seen.lock().unwrap(), [b"one".to_vec(), b"two".to_vec()]);
    assert!(cut);
}
