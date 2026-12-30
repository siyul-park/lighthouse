//! What Claude Code puts into a prompt that the person did not write. The
//! session does not know these formats, so the adapter removes them before the
//! session reads the prompt:
//!
//! - a paste, `<pasted_content id="…">` up to its closing tag (or the end,
//!   when the tag is missing) and the placeholder `[Pasted text #1 +20 lines]`
//!   of a collapsed one, becomes a quoted line, which the session already cuts
//!   out and counts as pasted;
//! - a block the harness inserts is cut whole;
//! - a message of another agent or of a task, or a system notification, makes
//!   the whole prompt machine text.
//!
//! A block is an opening tag at the start of a line and its closing tag. A tag
//! without its closing tag, inside a line or inside a code fence is the
//! person's text.

use std::{borrow::Cow, sync::LazyLock};

use regex::{Captures, Regex};

/// What stands for a paste: a quote the session cuts like any other.
const QUOTE: &str = "\n> \n";

/// The blocks that are a message to the agent: the prompt that holds one is
/// that message and the harness's words around it.
const MESSAGES: [&str; 3] = [
    "agent-message",
    "cross-session-message",
    "task-notification",
];

/// The blocks the harness adds beside the person's words.
const INSERTIONS: [&str; 4] = [
    "browser_instruction",
    "ide_opened_file",
    "ide_selection",
    "system-reminder",
];

/// A paste, whole or collapsed.
const PASTE: &str = r"<pasted_content\b[^>]*>.*?(?:</pasted_content\b[^>]*>|\z)|\[(?:Pasted text|Image|\.\.\.Truncated)[^\]]*\]";

static PASTES: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&format!("(?s){PASTE}")).expect("paste"));

/// One pass, so that what a paste, a block or a fence holds is not read again.
static MARKED: LazyLock<Regex> = LazyLock::new(|| {
    let blocks = |tags: &[&str]| {
        tags.iter()
            .map(|tag| format!(r"<{tag}(?:\s[^>]*)?>.*?</{tag}>"))
            .collect::<Vec<_>>()
            .join("|")
    };
    // A fence steps over a whole paste, whose lines do not close it.
    let fence = |mark: &str| format!(r"{mark}(?:{PASTE}|.)*?(?:^[ \t]*{mark}|\z)");
    Regex::new(&format!(
        r"(?ms)(?P<paste>{PASTE})|^[ \t]*(?:(?P<fence>{}|{})|(?P<message>{}|\[SYSTEM NOTIFICATION - NOT USER INPUT\])|(?P<insertion>{}))",
        fence("```"),
        fence("~~~"),
        blocks(&MESSAGES),
        blocks(&INSERTIONS),
    ))
    .expect("harness marks")
});

/// What of `prompt` is the person's, or `None` when none of it is.
pub(crate) fn persons(prompt: &str) -> Option<Cow<'_, str>> {
    let (mut message, mut inserted) = (false, false);
    let text = MARKED.replace_all(prompt, |found: &Captures<'_>| {
        if found.name("paste").is_some() {
            QUOTE.to_owned()
        } else if found.name("fence").is_some() {
            PASTES.replace_all(&found[0], QUOTE).into_owned()
        } else {
            message |= found.name("message").is_some();
            inserted = true;
            "\n".to_owned()
        }
    });
    if message {
        None
    } else if !inserted {
        Some(text)
    } else {
        let left = text.trim_matches('\n');
        (!left.trim().is_empty()).then(|| Cow::Owned(left.to_owned()))
    }
}
