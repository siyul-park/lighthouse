//! Where a command prints and what it reads.

use std::io::Write;

/// What a command prints to, and what it reads from its standard input when
/// it reads any.
pub(crate) struct Io<'a> {
    pub(crate) out: &'a mut dyn Write,
    pub(crate) err: &'a mut dyn Write,
    pub(crate) stdin: Option<String>,
}

impl<'a> Io<'a> {
    pub(crate) fn new(
        out: &'a mut dyn Write,
        err: &'a mut dyn Write,
        stdin: Option<String>,
    ) -> Self {
        Self { out, err, stdin }
    }
}
