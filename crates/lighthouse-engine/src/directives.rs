use lighthouse_model::ucm::CodeModel;
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::{Path, PathBuf},
};

use lighthouse_model::{
    Diagnostic, Position, Span, Suppressed, Suppression,
    annotation::{self, Directive, Form},
    squash,
    ucm::Comment,
};
use lighthouse_protocol::Comments;
use serde_json::{Value, json};

use crate::engine::Unsettled;

/// What the run knows about rules, which directives need to judge whether
/// they are used.
pub(crate) struct Gate<'a> {
    /// Rules enabled by the configuration.
    pub(crate) active: &'a BTreeSet<String>,
    /// Rules that ran in this run.
    pub(crate) selected: &'a BTreeSet<String>,
    /// The rules that did not finish, by file (`None`: the project).
    pub(crate) unsettled: &'a Unsettled,
    /// The text of a file of the run.
    pub(crate) text: &'a dyn Fn(&Path) -> Option<&'a str>,
    /// The rules of the catalog the run is judged by, as the nodes a directive
    /// refers to, by id.
    pub(crate) rules: &'a BTreeMap<String, Value>,
    /// The comment syntax of a language: the language of a file, which for the
    /// code a document embeds is the language of that code.
    pub(crate) syntax: &'a dyn Fn(&str) -> Option<&'a Comments>,
}

/// What applying the directives came to.
pub(crate) struct Applied {
    /// The findings that remain.
    pub(crate) kept: Vec<Diagnostic>,
    pub(crate) allowed: Vec<Suppressed>,
    /// What the directives of each file with one say, for the rules that
    /// judge them: one value per rule a directive names (one for a directive
    /// that names none), as [`directive`] describes it.
    pub(crate) directives: BTreeMap<PathBuf, Vec<Value>>,
}

/// The directives of one file read in source order: what each disables, which
/// ranges are open, and the findings about directives that are wrong.
struct Reader<'a> {
    /// The rules of the catalog, by id.
    rules: &'a BTreeMap<String, Value>,
    /// The line of the file's first code; a `lighthouse:disable` above it is
    /// at the top of the file.
    first_code: u32,
    claims: Vec<Claim<'a>>,
    /// The claims of the ranges still open, by rule.
    open: BTreeMap<String, Vec<usize>>,
    /// What the directives that are wrong say, with their claims' own below.
    directives: Vec<Value>,
}

impl<'a> Reader<'a> {
    fn read(&mut self, at: &'a Located<'a>) {
        let directive = &at.directive;
        if directive.rules.is_empty() {
            self.say(directive_value(at, "", None, None, self.rules));
            return;
        }
        if directive.form == Form::Enable {
            self.enable(at);
            return;
        }
        if directive.reason.is_none() {
            // Ignored: it claims nothing, so it is neither used nor unused.
            for (rule_index, rule) in directive.rules.iter().enumerate() {
                self.say(directive_value(
                    at,
                    rule,
                    None,
                    Some(rule_index),
                    self.rules,
                ));
            }
            return;
        }
        for (rule_index, id) in directive.rules.iter().enumerate() {
            let rule = id.clone();
            let coverage = if directive.form == Form::Line {
                Coverage::Line(at.line)
            } else if directive.form == Form::Disable {
                Coverage::Range {
                    from: if at.line < self.first_code {
                        1
                    } else {
                        at.line
                    },
                    to: None,
                }
            } else {
                Coverage::NextLine(at.line)
            };
            if matches!(coverage, Coverage::Range { .. }) {
                self.open
                    .entry(rule.clone())
                    .or_default()
                    .push(self.claims.len());
            }
            self.claims.push(Claim {
                at,
                rule,
                rule_index,
                coverage,
            });
        }
    }

    /// What the rules that judge directives are told of `at`.
    fn say(&mut self, value: Value) {
        self.directives.push(value);
    }

    /// `lighthouse:enable` ends the open ranges of the rules it names; one
    /// that closes nothing is reported.
    fn enable(&mut self, at: &'a Located<'a>) {
        for (rule_index, id) in at.directive.rules.iter().enumerate() {
            let rule = id.clone();
            let closed = self.open.remove(&rule);
            self.say(directive_value(
                at,
                &rule,
                Some(closed.is_some()),
                Some(rule_index),
                self.rules,
            ));
            for range in closed.into_iter().flatten() {
                if let Coverage::Range { to, .. } = &mut self.claims[range].coverage {
                    *to = Some(at.line);
                }
            }
        }
    }
}

/// One rule named by one directive that disables it.
struct Claim<'a> {
    at: &'a Located<'a>,
    /// The rule's current id.
    rule: String,
    /// Its position in the directive's rule list.
    rule_index: usize,
    coverage: Coverage,
}

/// A directive on a line of a comment of the file being read.
struct Located<'a> {
    comment: &'a Comment,
    /// The index of the directive's line in the comment's text.
    index: usize,
    /// The directive's line in the file.
    line: u32,
    directive: Directive,
}

/// Which findings a claim reaches.
#[derive(Clone, Copy)]
enum Coverage {
    /// The line after the directive and its own line; and the symbol the
    /// comment documents, when the directive is the last line of the comment.
    NextLine(u32),
    /// The directive's own line.
    Line(u32),
    /// From a line to the matching `lighthouse:enable` (exclusive), or to the
    /// end of the file.
    Range { from: u32, to: Option<u32> },
}

/// The comment syntaxes of a file: its own language's, and the languages of
/// the code it embeds.
struct Syntaxes<'a> {
    own: Vec<&'a Comments>,
    embedded: Vec<&'a Comments>,
}

impl Syntaxes<'_> {
    /// The directives of a comment's text: the first syntax that finds any
    /// decides.
    fn read(&self, text: &str) -> Vec<(usize, Directive)> {
        self.own
            .iter()
            .chain(&self.embedded)
            .map(|syntax| annotation::directives(text, syntax))
            .find(|found| !found.is_empty())
            .unwrap_or_default()
    }
}

/// Applies the suppression directives of the project to `found`: a finding of
/// a named rule that a directive reaches is removed and returned as allowed,
/// whatever its severity. A directive that disables without a reason is
/// ignored. What each directive said and whether it suppressed anything is
/// returned for the rules that judge directives.
pub(crate) fn apply<'g>(
    found: Vec<Diagnostic>,
    project: &dyn CodeModel,
    gate: &'g Gate<'g>,
) -> Applied {
    let mut allowed = Vec::new();
    let mut open = Vec::new();
    for mut diagnostic in found {
        match diagnostic.suppression.take() {
            Some(suppression) => allowed.push(Suppressed {
                diagnostic,
                suppression,
            }),
            None => open.push(diagnostic),
        }
    }
    // Where the findings stand, by file and rule, so that a claim looks at
    // its own rule's findings of its own file only.
    let mut index: HashMap<PathBuf, HashMap<String, Vec<usize>>> = HashMap::new();
    for (n, d) in open.iter().enumerate() {
        index
            .entry(d.file.clone())
            .or_default()
            .entry(d.rule_id.clone())
            .or_default()
            .push(n);
    }
    let mut found: Vec<Option<Diagnostic>> = open.into_iter().map(Some).collect();
    let mut directives = BTreeMap::new();
    for file in project.files() {
        // A file's comments are those of its own language and, in a document
        // that embeds code, of the languages of that code.
        let syntaxes = Syntaxes {
            own: [file.language.as_str(), file.analysis_language()]
                .into_iter()
                .filter_map(|language| (gate.syntax)(language))
                .collect(),
            embedded: file
                .regions
                .iter()
                .filter_map(|region| (gate.syntax)(&region.language))
                .collect(),
        };
        let located = locate(project, &file.path, &syntaxes);
        if located.is_empty() {
            continue;
        }
        let first_code = (gate.text)(&file.path).map_or(u32::MAX, |text| {
            first_code_line(project, &file.path, text, syntaxes.own.first().copied())
        });
        let mut reader = Reader {
            rules: gate.rules,
            first_code,
            claims: Vec::new(),
            open: BTreeMap::new(),
            directives: Vec::new(),
        };
        for at in &located {
            reader.read(at);
        }
        let Reader {
            claims,
            directives: mut said,
            ..
        } = reader;
        let here = index.get(&file.path);
        for claim in &claims {
            let taken = take(&mut found, here, claim);
            said.push(claimed(gate, claim, &file.path, !taken.is_empty()));
            let reason = claim.at.directive.reason.clone().unwrap_or_default();
            allowed.extend(taken.into_iter().map(|diagnostic| Suppressed {
                diagnostic,
                suppression: Suppression::in_source_at(reason.clone(), claim.at.line),
            }));
        }
        directives.insert(file.path.clone(), said);
    }
    Applied {
        kept: found.into_iter().flatten().collect(),
        allowed,
        directives,
    }
}

/// The line of the first thing in `file` that is neither blank, comment nor
/// front matter, or `u32::MAX` when it has none: a `lighthouse:disable` above
/// it is at the top of the file, and that is where one is written. Imports are
/// code. `syntax` is the comment syntax of the file's language.
pub fn first_code_line(
    project: &dyn CodeModel,
    file: &Path,
    text: &str,
    syntax: Option<&Comments>,
) -> u32 {
    let comments: Vec<_> = project.comments_in(file).collect();
    let covered = |line: u32, content: &str| {
        comments.iter().any(|c| {
            let (start, end) = (c.span.start, c.span.end);
            if line < start.line || line > end.line {
                return false;
            }
            // On the comment's first line, only a comment that starts the
            // line covers it. The byte column may split a UTF-8 character;
            // `get` below treats that as not covered instead of panicking.
            start.line < line || {
                let before = (content.len()).min(start.col.saturating_sub(1) as usize);
                content
                    .get(..before)
                    .is_some_and(|text| text.trim().is_empty())
            }
        })
    };
    text.lines()
        .enumerate()
        .skip(front_matter(text, syntax))
        .map(|(at, content)| (count(at) + 1, content))
        .find(|(line, content)| !content.trim().is_empty() && !covered(*line, content))
        .map_or(u32::MAX, |(line, _)| line)
}

/// The directives of the comments of `file`, in source order.
fn locate<'a>(project: &'a dyn CodeModel, file: &Path, syntaxes: &Syntaxes) -> Vec<Located<'a>> {
    project
        .comments_in(file)
        .flat_map(|comment| {
            syntaxes
                .read(&comment.text)
                .into_iter()
                .map(move |(index, directive)| Located {
                    comment,
                    index,
                    line: comment.span.start.line + count(index),
                    directive,
                })
        })
        .collect()
}

/// What a claim of a directive says, for the rules that judge directives:
/// whether it suppressed a finding (`used`), and whether its rule could have
/// fired (`settled`), so that a claim that suppressed nothing is stale.
fn claimed(gate: &Gate, claim: &Claim, file: &Path, used: bool) -> Value {
    let mut value = directive_value(
        claim.at,
        &claim.rule,
        None,
        Some(claim.rule_index),
        gate.rules,
    );
    value["used"] = json!(used);
    value["settled"] = json!(settled(gate, &claim.rule, file));
    value["opens"] = json!(matches!(claim.coverage, Coverage::Range { .. }));
    value
}

/// Removes and returns the findings of the claim's rule that it reaches;
/// `here` is where the findings of the claim's file stand, by rule.
fn take(
    found: &mut [Option<Diagnostic>],
    here: Option<&HashMap<String, Vec<usize>>>,
    claim: &Claim,
) -> Vec<Diagnostic> {
    let slots = here
        .and_then(|rules| rules.get(&claim.rule))
        .map_or(&[][..], Vec::as_slice);
    let mut taken = Vec::new();
    for &n in slots {
        if found[n].as_ref().is_some_and(|d| reaches(claim, d)) {
            taken.extend(found[n].take());
        }
    }
    taken
}

fn reaches(claim: &Claim, d: &Diagnostic) -> bool {
    let line = d.span.start.line;
    match claim.coverage {
        Coverage::NextLine(at) => line == at || line == at + 1 || documents(claim, d),
        Coverage::Line(at) => line == at,
        Coverage::Range { from, to } => line >= from && to.is_none_or(|to| line < to),
    }
}

/// Whether the finding is about the symbol the claim's comment documents: a
/// directive on the last line of its comment reaches the symbol declared
/// below it, doc comments and attributes in between included.
fn documents(claim: &Claim, d: &Diagnostic) -> bool {
    let comment = claim.at.comment;
    claim.at.line == comment.span.end.line
        && comment.file == d.file
        && comment
            .attached_to
            .as_ref()
            .is_some_and(|id| d.symbol.as_deref() == Some(id.as_str()))
}

/// A directive for `rule` is unused when the rule could have fired: it ran
/// and finished at `file` (and, if it judges the project, there), or the
/// configuration does not enable it at all (so it never will).
fn settled(gate: &Gate, rule: &str, file: &Path) -> bool {
    let finished = |at: Option<PathBuf>| !gate.unsettled.contains(&(rule.to_owned(), at));
    let ran = gate.selected.contains(rule) && finished(Some(file.to_owned())) && finished(None);
    ran || !gate.active.contains(rule)
}

/// What one rule named by a directive, or a directive that names none (`rule_id`
/// is empty), says: the rule as written (`rule_id`) and the rule of the catalog
/// it names (`rule`, which is left out when the catalog has no such rule), all
/// the ids the directive names (`rule_ids`), the reason (null
/// when it gives none), the marker and form as written, and where it is. A
/// claim is `used` when it suppressed something, `settled` when its rule could
/// have fired, `opens` when it opens a range; `closes` is for `enable`, true
/// when it ended a range. `snippet` identifies it between runs, `place` is
/// where a finding about it is reported, `span` is the whole directive, and
/// `rule_span` is the span a fix removes for one rule.
fn directive_value(
    at: &Located,
    rule: &str,
    closes: Option<bool>,
    rule_index: Option<usize>,
    rules: &BTreeMap<String, Value>,
) -> Value {
    let comment = at.comment;
    let mut snippet = squash(&comment.text);
    if at.index > 0 {
        snippet.push_str(&format!(" #{}", at.index));
    }
    let mut value = json!({
        "rule_id": rule,
        "rule_ids": at.directive.rules,
        "reason": at.directive.reason,
        "marker": at.directive.marker,
        "form": at.directive.form.as_str(),
        "used": false,
        "settled": true,
        "opens": false,
        "closes": closes.unwrap_or(true),
        "line": at.line,
        "snippet": snippet,
        "place": place(at),
        "span": directive_span(at),
        "rule_span": rule_span(at, rule_index),
    });
    if let Some(node) = rules.get(rule) {
        value["rule"] = node.clone();
    }
    value
}

/// The span to remove for one rule claim. With multiple rules, remove only
/// that id and its adjacent comma; the directive and the other ids stay.
fn rule_span(at: &Located, index: Option<usize>) -> Span {
    if at.directive.rules.len() <= 1 {
        return directive_span(at);
    }
    let Some(index) = index.filter(|index| *index < at.directive.rules.len()) else {
        return directive_span(at);
    };
    let line = at.comment.text.lines().nth(at.index).unwrap_or_default();
    let Some(marker) = line.find(at.directive.marker) else {
        return directive_span(at);
    };
    let start = marker + at.directive.marker.len();
    let tail = &line[start..];
    let end = tail.find(" --").unwrap_or(tail.len());
    let list = &tail[..end];
    let leading = list.len() - list.trim_start().len();
    let list = &list[leading..];
    let mut ranges = Vec::new();
    let mut offset = 0;
    for item in list.split(',') {
        let name = item.trim();
        if name.is_empty() {
            return directive_span(at);
        }
        let item_start = item.find(name).unwrap_or_default();
        let from = start + leading + offset + item_start;
        ranges.push((from, from + name.len()));
        offset += item.len() + 1;
    }
    let Some((from, to)) = ranges.get(index).copied() else {
        return directive_span(at);
    };
    let (from, to) = if index == 0 {
        (from, ranges[1].0)
    } else {
        (ranges[index - 1].1, to)
    };
    let column = if at.index == 0 {
        at.comment.span.start.col
    } else {
        1
    };
    Span {
        start: Position {
            line: at.line,
            col: column.saturating_add(count(from)),
        },
        end: Position {
            line: at.line,
            col: column.saturating_add(count(to)),
        },
    }
}

/// Where a finding about the directive is reported: the comment, or, for a
/// directive on a later line of a comment, that line.
fn place(at: &Located) -> Span {
    if at.index == 0 {
        return at.comment.span;
    }
    let line = at.comment.text.lines().nth(at.index).unwrap_or_default();
    let width = count(line.trim_end().len());
    Span {
        start: Position {
            line: at.line,
            col: 1,
        },
        end: Position {
            line: at.line,
            col: 1 + width,
        },
    }
}

/// The span of the comment's line that holds the directive: from the
/// comment's own start on its first line, the whole line (newline included)
/// on a later one. A fix that removes it leaves the rest of the comment.
fn directive_span(at: &Located) -> Span {
    let comment = at.comment;
    let number = at.line;
    if at.index > 0 {
        return Span {
            start: Position {
                line: number,
                col: 1,
            },
            end: Position {
                line: number + 1,
                col: 1,
            },
        };
    }
    let first = comment.text.lines().next().unwrap_or_default();
    let width = count(first.trim_end_matches('\r').len());
    Span {
        start: comment.span.start,
        end: Position {
            line: number,
            col: comment.span.start.col + width,
        },
    }
}

/// How many lines the front matter of `text` takes: a document, in a language
/// whose only comments are blocks (Markdown), may open with it between two
/// `---` lines, as the parser of the language reads it.
fn front_matter(text: &str, syntax: Option<&Comments>) -> usize {
    let fence = |line: &str| line.trim_end() == "---";
    let mut lines = text.lines();
    let opens = syntax.is_some_and(|syntax| syntax.line_comment.is_none())
        && lines.next().is_some_and(fence);
    opens
        .then(|| lines.position(fence))
        .flatten()
        .map_or(0, |closing| closing + 2)
}

/// A line count as the `u32` positions are in; a comment is never that long.
fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests;
