use lighthouse_protocol::Comments;

/// Rule id of the finding for a directive that gives no reason.
pub const ANNOTATION_REASON: &str = "core/allow-reason";
/// Rule id of the finding for a directive that suppresses nothing.
pub const UNUSED_ALLOW: &str = "core/no-unused-allow";

const REASON_SEPARATOR: &str = "--";

/// Every marker a directive can start with, longest first so that
/// `lighthouse:disable-next-line` is not read as `lighthouse:disable`, with
/// its form.
const MARKERS: [(&str, Form); 4] = [
    ("lighthouse:disable-next-line", Form::NextLine),
    ("lighthouse:disable-line", Form::Line),
    ("lighthouse:disable", Form::Disable),
    ("lighthouse:enable", Form::Enable),
];

vocabulary!(Form, "directive form" {
    Disable => "disable",
    Enable => "enable",
    NextLine => "disable-next-line",
    Line => "disable-line",
});

impl Form {
    /// Whether the form needs a reason: every form that disables.
    pub fn needs_reason(self) -> bool {
        self != Self::Enable
    }
}

/// A suppression directive: a comment line that starts with one of the
/// markers, after its comment markers. There is no form without ids: a
/// directive that names none suppresses nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Directive {
    pub form: Form,
    /// The marker as it was written, such as `lighthouse:disable-next-line`.
    pub marker: &'static str,
    pub rules: Vec<String>,
    /// Why the finding is acceptable here; a directive that disables without
    /// one does not suppress anything.
    pub reason: Option<String>,
}

/// What a directive does, in the ESLint forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    /// `lighthouse:disable <id>[, <id>] -- <reason>`: from this comment to a
    /// matching `lighthouse:enable`, or to the end of the file; at the top of
    /// a file, the whole file.
    Disable,
    /// `lighthouse:enable <id>[, <id>]`: ends a range.
    Enable,
    /// `lighthouse:disable-next-line <id>[, <id>] -- <reason>`: the next line
    /// and the symbol declared there.
    NextLine,
    /// `lighthouse:disable-line <id>[, <id>] -- <reason>`: this line.
    Line,
}

/// Every directive of a comment's text with the index of its line in the text:
/// adjacent line comments form one comment, and each line may hold one. A
/// language's `syntax` says which tokens a line starts after and ends before;
/// a language that declares none has no directive. Prose that merely mentions a
/// marker mid-line is not a directive, and a documentation comment (`///`,
/// `//!`, `/** */`, `/*! */`) never holds one where the syntax has `//` or
/// `/*`.
pub fn directives(comment: &str, syntax: &Comments) -> Vec<(usize, Directive)> {
    if syntax.is_empty() || documents(comment, syntax) {
        return Vec::new();
    }
    comment
        .lines()
        .enumerate()
        .filter_map(|(at, line)| Some((at, parse_line(line, syntax)?)))
        .collect()
}

/// Whether the comment documents an item rather than annotates code.
fn documents(comment: &str, syntax: &Comments) -> bool {
    syntax.block_comment.as_ref().is_some_and(|[open, _]| {
        open == "/*"
            && ((comment.starts_with("/**") && !comment.starts_with("/**/"))
                || comment.starts_with("/*!"))
    })
}

fn parse_line(line: &str, syntax: &Comments) -> Option<Directive> {
    let start = line.trim_start();
    if syntax.line_comment.as_deref() == Some("//")
        && ((start.starts_with("///") && !start.starts_with("////")) || start.starts_with("//!"))
    {
        return None;
    }
    let (line, closed) = opened(start, syntax)?;
    let (marker, form, rest) = MARKERS.iter().find_map(|&(marker, form)| {
        let rest = line.strip_prefix(marker)?;
        (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some((marker, form, rest))
    })?;
    let rest = rest.trim_end();
    let rest = closed
        .and_then(|close| rest.strip_suffix(close))
        .unwrap_or(rest)
        .trim_end();
    let (rules, reason) = match rest.split_once(&format!(" {REASON_SEPARATOR}")) {
        Some((rules, reason)) => (rules, Some(reason.trim()).filter(|r| !r.is_empty())),
        None => (rest, None),
    };
    let rules: Vec<String> = rules
        .split(',')
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(str::to_owned)
        .collect();
    Some(Directive {
        form,
        marker,
        rules,
        reason: reason.map(str::to_owned),
    })
}

/// What follows the comment's opening token on `line` (already without its
/// leading blanks), and the closing token the line may end with. A line
/// token repeats (`////`), a continuation line of a block starts with
/// the `*` of a `/* */` block, and a line with no token is a later line of a
/// block; in a language that has no block comments such a line is no comment.
fn opened<'a, 'c>(line: &'a str, syntax: &'c Comments) -> Option<(&'a str, Option<&'c str>)> {
    let block = syntax.block_comment.as_ref();
    let close = block.map(|[_, close]| close.as_str());
    if let Some(token) = syntax.line_comment.as_deref()
        && line.starts_with(token)
    {
        return Some((trimmed(line.trim_start_matches(token)), None));
    }
    if let Some([open, _]) = block {
        if let Some(rest) = line.strip_prefix(open.as_str()) {
            return Some((trimmed(rest), close));
        }
        if open.ends_with('*') {
            let rest = line.trim_start_matches('*');
            return Some((trimmed(rest), close));
        }
    }
    block.map(|_| (line, close))
}

fn trimmed(text: &str) -> &str {
    text.trim_start()
}
