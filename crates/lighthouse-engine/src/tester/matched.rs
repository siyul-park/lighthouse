//! How the output of a rule on an example meets what the example expects: one
//! matcher for `rule test`, which fails on a mismatch, and for the labels
//! `rule eval` reads, which only tell what was met.

use std::fmt::Write as _;

use lighthouse_model::slashed;
use lighthouse_spec::Example;

use crate::Run;

/// How the findings and candidates of a checker meet the `expect` of an
/// example. A candidate is a subject a check suspects and a model would judge.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Matched {
    /// Lines of `expect` met by a candidate: their verdict is a model's.
    pub(crate) met_by_candidate: Vec<u32>,
    /// Lines of `expect` met by neither a finding nor a candidate.
    pub(crate) missing: Vec<u32>,
    /// Lines of `expect` met by a candidate where the check decides, and a
    /// candidate is not what a decided check expects.
    pub(crate) refused: Vec<u32>,
    /// Findings no `expect` names, every one for a valid example.
    pub(crate) unexpected: Vec<(u32, String)>,
    /// Lines of `expect` whose finding or candidate lacks the expected
    /// message: the line, the message and the text it lacks.
    pub(crate) wrong_message: Vec<(u32, String, String)>,
    /// Every finding of the checker, by line and message.
    pub(crate) findings: Vec<(u32, String)>,
    /// The line of every candidate of the checker, ascending.
    pub(crate) candidate_lines: Vec<u32>,
    /// The lines of `expect`, in its order, as `path:line` where the example
    /// has several files.
    pub(crate) expected: Vec<String>,
    /// The findings and candidates of the checker, as `rule test` tells them.
    told: String,
    /// What met each line of `expect`, in its order.
    pub hits: Vec<Option<Hit>>,
}

/// What met a line of `expect`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    /// A candidate, not a finding.
    pub candidate: bool,
    /// The fingerprint of the finding or candidate.
    pub fingerprint: String,
}

/// A finding or candidate of the checker.
struct Seen {
    file: String,
    line: u32,
    message: String,
    fingerprint: String,
}

impl Matched {
    /// The failure line of `rule test`, when a line of `expect` is not met, a
    /// finding is not expected or a message is not the expected one.
    pub(crate) fn failure(&self) -> Option<String> {
        let mut told = Vec::new();
        for line in &self.refused {
            told.push(format!(
                "expected a finding at line {line}, got a candidate"
            ));
        }
        if !self.missing.is_empty() || !self.unexpected.is_empty() {
            told.push(format!(
                "expected diagnostics at lines [{}], got {}",
                self.expected.join(", "),
                self.describe()
            ));
        }
        for (line, message, text) in &self.wrong_message {
            told.push(format!("line {line}: `{message}` lacks `{text}`"));
        }
        (!told.is_empty()).then(|| told.join("; "))
    }

    /// The findings and candidates of the checker, as `rule test` tells them.
    pub(crate) fn describe(&self) -> String {
        self.told.clone()
    }
}

/// Matches the findings and candidates of `checker` in `run` against the
/// `expect` of `example`, one finding or candidate to a line. A candidate
/// meets a line only when `candidates_meet`: the check there decides nothing
/// without a model. Never fails: the caller decides what a mismatch is.
pub fn matched(example: &Example, checker: &str, run: &Run, candidates_meet: bool) -> Matched {
    let own = |diagnostics: &[lighthouse_model::Diagnostic]| -> Vec<Seen> {
        let mut own: Vec<Seen> = diagnostics
            .iter()
            .filter(|d| d.rule_id == checker)
            .map(|d| Seen {
                file: slashed(&d.file),
                line: d.span.start.line,
                message: d.message.clone(),
                fingerprint: d.fingerprint.as_str().to_owned(),
            })
            .collect();
        own.sort_by_key(|seen| seen.line);
        own
    };
    let multi = example.files.len() > 1;
    let mut findings = own(&run.diagnostics);
    let mut candidates = own(&run.reviews);
    let mut matched = Matched {
        findings: findings
            .iter()
            .map(|seen| (seen.line, seen.message.clone()))
            .collect(),
        candidate_lines: candidates.iter().map(|seen| seen.line).collect(),
        expected: example
            .expect
            .iter()
            .map(|expect| place(multi, expect.path.as_deref(), expect.line))
            .collect(),
        told: describe_in(
            findings.iter().map(|seen| {
                (
                    place(multi, Some(&seen.file), seen.line),
                    seen.message.as_str(),
                )
            }),
            candidates
                .iter()
                .map(|seen| place(multi, Some(&seen.file), seen.line)),
        ),
        ..Matched::default()
    };
    // A line that names its file is met first, so a line that does not cannot
    // take the finding it needs; `hits` stays in the order of `expect`.
    let mut order: Vec<usize> = (0..example.expect.len()).collect();
    order.sort_by_key(|&index| example.expect[index].path.is_none());
    matched.hits = vec![None; example.expect.len()];
    for index in order {
        let expect = &example.expect[index];
        let wanted = expect.path.as_deref().map(|path| slashed(path.as_ref()));
        let at = |seen: &Seen| {
            seen.line == expect.line && wanted.as_ref().is_none_or(|path| *path == seen.file)
        };
        let lacking = |message: &str| {
            expect
                .message
                .as_deref()
                .filter(|text| !message.contains(*text))
                .map(|text| (expect.line, message.to_owned(), text.to_owned()))
        };
        let hit = if let Some(index) = findings.iter().position(at) {
            let seen = findings.remove(index);
            matched.wrong_message.extend(lacking(&seen.message));
            Some(Hit {
                candidate: false,
                fingerprint: seen.fingerprint,
            })
        } else if let Some(index) = candidates.iter().position(at) {
            let seen = candidates.remove(index);
            if candidates_meet {
                matched.met_by_candidate.push(expect.line);
                matched.wrong_message.extend(lacking(&seen.message));
                Some(Hit {
                    candidate: true,
                    fingerprint: seen.fingerprint,
                })
            } else {
                matched.refused.push(expect.line);
                None
            }
        } else {
            matched.missing.push(expect.line);
            None
        };
        matched.hits[index] = hit;
    }
    matched.missing.sort_unstable();
    matched.refused.sort_unstable();
    matched.met_by_candidate.sort_unstable();
    matched.unexpected = findings
        .into_iter()
        .map(|seen| (seen.line, seen.message))
        .collect();
    matched
}

/// The findings and candidates, told by line: `[3: message] [5 (candidate)]`,
/// or `none`.
pub(super) fn describe(findings: &[(u32, String)], candidates: &[u32]) -> String {
    describe_in(
        findings
            .iter()
            .map(|(line, message)| (line.to_string(), message.as_str())),
        candidates.iter().map(u32::to_string),
    )
}

/// `path:line` where the example has several files, else the line.
fn place(multi: bool, path: Option<&str>, line: u32) -> String {
    match path {
        Some(path) if multi => format!("{path}:{line}"),
        _ => line.to_string(),
    }
}

fn describe_in<'a>(
    findings: impl Iterator<Item = (String, &'a str)>,
    candidates: impl Iterator<Item = String>,
) -> String {
    let mut out = String::new();
    for (place, message) in findings {
        let _ = write!(out, "[{place}: {message}] ");
    }
    for place in candidates {
        let _ = write!(out, "[{place} (candidate)] ");
    }
    if out.is_empty() {
        return "none".to_owned();
    }
    out.trim_end().to_owned()
}

#[cfg(test)]
mod tests {
    use lighthouse_model::{Abstained, Diagnostic, Fingerprint, Position, Severity, Span};
    use lighthouse_plugin::NEUTRAL;
    use lighthouse_spec::{ExampleKind, Expect};
    use serde_json::Map;

    use super::*;

    fn diagnostic(line: u32, message: &str, review: bool) -> Diagnostic {
        in_file("a.txt", line, message, review)
    }

    fn in_file(file: &str, line: u32, message: &str, review: bool) -> Diagnostic {
        let at = Position { line, col: 1 };
        let mut found = Diagnostic::new(
            "p/a",
            Severity::Warn,
            message,
            file,
            Span { start: at, end: at },
            Fingerprint::new("p/a", "a.txt", &format!("{line}{message}")),
        );
        found.review = review.then_some(Abstained::Unbound);
        found
    }

    fn example(kind: ExampleKind, expect: &[(u32, Option<&str>)]) -> Example {
        Example {
            name: "e".to_owned(),
            language: NEUTRAL.to_owned(),
            kind,
            files: Vec::new(),
            canonical: false,
            expect: expect
                .iter()
                .map(|(line, message)| Expect {
                    line: *line,
                    path: None,
                    message: message.map(str::to_owned),
                })
                .collect(),
            params: Map::new(),
            attributes: Default::default(),
            fixed: Vec::new(),
            conflicts: Vec::new(),
        }
    }

    fn run(findings: &[(u32, &str)], candidates: &[(u32, &str)]) -> Run {
        Run {
            diagnostics: findings
                .iter()
                .map(|(line, message)| diagnostic(*line, message, false))
                .collect(),
            reviews: candidates
                .iter()
                .map(|(line, message)| diagnostic(*line, message, true))
                .collect(),
            ..Run::default()
        }
    }

    #[test]
    fn a_finding_meets_the_line_it_is_on() {
        let own = example(ExampleKind::Invalid, &[(2, None)]);

        let met = matched(&own, "p/a", &run(&[(2, "bad")], &[]), false);

        assert_eq!(met.failure(), None);
        assert_eq!(met.hits[0].as_ref().map(|hit| hit.candidate), Some(false));
    }

    #[test]
    fn a_candidate_meets_a_line_only_where_a_model_decides() {
        let own = example(ExampleKind::Invalid, &[(2, None)]);
        let seen = run(&[], &[(2, "suspect")]);

        let by_model = matched(&own, "p/a", &seen, true);
        let by_check = matched(&own, "p/a", &seen, false);

        assert_eq!(by_model.met_by_candidate, [2]);
        assert_eq!(by_model.failure(), None);
        assert_eq!(
            by_check.failure().as_deref(),
            Some("expected a finding at line 2, got a candidate")
        );
    }

    #[test]
    fn a_line_nothing_is_on_is_missing_and_told_with_what_there_is() {
        let own = example(ExampleKind::Invalid, &[(1, None)]);

        let met = matched(&own, "p/a", &run(&[(3, "bad")], &[(5, "maybe")]), true);

        assert_eq!(met.missing, [1]);
        assert_eq!(
            met.failure().as_deref(),
            Some("expected diagnostics at lines [1], got [3: bad] [5 (candidate)]")
        );
        assert_eq!(met.candidate_lines, [5]);
        assert_eq!(met.describe(), "[3: bad] [5 (candidate)]");
    }

    #[test]
    fn what_an_example_does_not_expect_is_unexpected_or_left_over() {
        let valid = example(ExampleKind::Valid, &[]);

        let met = matched(&valid, "p/a", &run(&[(1, "bad")], &[(2, "maybe")]), true);

        assert_eq!(met.unexpected, [(1, "bad".to_owned())]);
        assert_eq!(met.candidate_lines, [2]);
    }

    #[test]
    fn the_message_an_example_expects_is_checked_in_findings_and_candidates() {
        let own = example(
            ExampleKind::Invalid,
            &[(1, Some("nope")), (2, Some("nope"))],
        );

        let met = matched(&own, "p/a", &run(&[(1, "bad")], &[(2, "maybe")]), true);

        assert_eq!(
            met.failure().as_deref(),
            Some("line 1: `bad` lacks `nope`; line 2: `maybe` lacks `nope`")
        );
    }

    #[test]
    fn only_the_diagnostics_of_the_checker_are_matched() {
        let own = example(ExampleKind::Invalid, &[(1, None)]);

        let met = matched(&own, "p/other", &run(&[(1, "bad")], &[]), true);

        assert_eq!(met.missing, [1]);
    }

    #[test]
    fn a_line_with_a_path_is_met_only_in_that_file() {
        let seen = Run {
            diagnostics: vec![
                in_file("parse.py", 4, "bad", false),
                in_file("test_parse.py", 4, "bad", false),
            ],
            ..Run::default()
        };
        let expecting = |paths: &[&str]| {
            let mut own = example(ExampleKind::Invalid, &vec![(4, None); paths.len()]);
            for (expect, path) in own.expect.iter_mut().zip(paths) {
                expect.path = Some((*path).to_owned());
            }
            matched(&own, "p/a", &seen, false)
        };

        assert_eq!(expecting(&["parse.py", "test_parse.py"]).failure(), None);
        let one = expecting(&["test_parse.py"]);
        assert_eq!(one.missing, Vec::<u32>::new());
        assert_eq!(one.unexpected, [(4, "bad".to_owned())]);
        assert_eq!(expecting(&["other.py"]).missing, [4]);
    }

    #[test]
    fn a_line_without_a_path_does_not_take_the_finding_a_line_with_one_needs() {
        let mut own = example(ExampleKind::Invalid, &[(4, None), (4, None)]);
        own.expect[1].path = Some("a.txt".to_owned());
        let seen = Run {
            diagnostics: vec![
                in_file("a.txt", 4, "bad", false),
                in_file("b.txt", 4, "bad", false),
            ],
            ..Run::default()
        };

        let met = matched(&own, "p/a", &seen, false);

        assert_eq!(met.failure(), None);
    }

    #[test]
    fn a_failure_in_an_example_of_several_files_names_the_files() {
        let mut own = example(ExampleKind::Invalid, &[(4, None)]);
        own.expect[0].path = Some("test_parse.py".to_owned());
        own.files = vec![
            lighthouse_spec::ExampleFile::inline("parse.py", "x"),
            lighthouse_spec::ExampleFile::inline("test_parse.py", "x"),
        ];
        let seen = Run {
            diagnostics: vec![in_file("parse.py", 4, "bad", false)],
            ..Run::default()
        };

        let met = matched(&own, "p/a", &seen, false);

        assert_eq!(
            met.failure().as_deref(),
            Some("expected diagnostics at lines [test_parse.py:4], got [parse.py:4: bad]")
        );
    }
}
