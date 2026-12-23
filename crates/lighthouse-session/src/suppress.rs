//! Writing the directive that suppresses a finding where the finding is, and
//! checking that it does what it should before it is kept.
//!
//! A finding whose file is source code of a language that declares comments
//! is suppressed in the code, by one new directive line. The narrowest form
//! that verifies is written: `disable-next-line` above the finding, else the
//! `disable` of its file; a finding about the file itself has only the latter.
//! The write is verified over an overlay of the file: the project is checked
//! again with the directive in place, and the directive is kept only if it
//! reaches the finding and hides nothing of another rule. When no form can
//! hold a directive or verifies, the suppression goes to the judgment log
//! instead, and says why.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    fs,
    path::{Path, PathBuf},
};

use lighthouse_engine::{Engine, Outcome, Overlays, first_code_line};
use lighthouse_model::{Diagnostic, Suppressed, SuppressionKind, SuppressionStatus};
use lighthouse_spec::{Catalog, SubjectKind};
use lighthouse_store::{FindingRecord, Store};
use schemars::JsonSchema;
use serde::Serialize;

use crate::{Result, Session, cofiring, findings::allowance};

/// Where a suppression went.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Placed {
    /// `inSource` when a directive was written, else `external`.
    pub kind: SuppressionKind,
    pub status: SuppressionStatus,
    /// The file of the directive written and its line.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// Why the suppression is not in the code: the target cannot hold a
    /// directive, or the directive would have changed something else.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    /// How many other findings of the rule the directive allows as well.
    #[serde(skip_serializing_if = "is_zero")]
    pub also_allowed: usize,
}

impl Placed {
    /// A suppression recorded in the judgment log, for a reason when it
    /// could have been in the code.
    pub(crate) fn external(refused: Option<String>) -> Self {
        Self {
            kind: SuppressionKind::External,
            status: SuppressionStatus::Accepted,
            file: None,
            line: None,
            refused,
            also_allowed: 0,
        }
    }

    /// A suppression an agent proposed, awaiting review.
    pub(crate) fn proposal() -> Self {
        Self {
            status: SuppressionStatus::UnderReview,
            ..Self::external(None)
        }
    }

    fn written(file: &str, line: u32, also_allowed: usize) -> Self {
        Self {
            kind: SuppressionKind::InSource,
            status: SuppressionStatus::Accepted,
            file: Some(file.to_owned()),
            line: Some(line),
            refused: None,
            also_allowed,
        }
    }
}

/// What a directive covers: the line it goes before, or its whole file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    NextLine,
    File,
}

impl Form {
    /// The forms for `finding`, narrowest first. A finding about its file has
    /// no line of its own: one that names no symbol, of a rule whose check
    /// selects the file.
    fn of(catalog: &Catalog, finding: &FindingRecord, language: &str) -> &'static [Self] {
        let file_subject = finding.symbol.is_none()
            && catalog
                .rule(&finding.rule)
                .and_then(|rule| cofiring::selected(rule, Some(language)))
                == Some(SubjectKind::File);
        if file_subject {
            &[Self::File]
        } else {
            &[Self::NextLine, Self::File]
        }
    }
}

/// The file and place a directive is written in.
struct Target {
    text: String,
    line_end: &'static str,
    /// The comment of the directive.
    comment: String,
    /// The 0-based index of the line the directive goes before.
    at: usize,
    indent: String,
    /// Whether the language writes directives tight, so that godoc leaves
    /// them out and a group of doc comments wants a blank `//` before them.
    tight: Option<String>,
}

impl Target {
    /// The target of the directive of `form` for `finding`, or why it has none.
    fn build(
        engine: &Engine,
        before: &Outcome,
        root: &Path,
        (finding, why): (&FindingRecord, &str),
        form: Form,
    ) -> std::result::Result<Self, String> {
        if why.contains('\n') || why.contains('\r') {
            return Err("a directive holds one line, and the reason has several".to_owned());
        }
        let file = finding.path.as_str();
        let known = before
            .file(Path::new(file))
            .ok_or("the finding is not in a file of the project")?;
        if known.generated {
            return Err("the file is generated: a directive would be overwritten".to_owned());
        }
        let language = known.lang.as_str();
        let syntax = engine
            .comments(language)
            .filter(|syntax| !syntax.is_empty())
            .ok_or_else(|| format!("{language} declares no comment syntax"))?;
        let text = fs::read_to_string(root.join(file)).map_err(|e| format!("{file}: {e}"))?;
        let file_form = form == Form::File;
        let verb = if file_form {
            "disable"
        } else {
            "disable-next-line"
        };
        let body = format!("lighthouse:{verb} {} -- {why}", finding.rule);
        let comment = syntax
            .comment_of(&body)
            .ok_or_else(|| format!("{language} declares no comment syntax"))?;
        if let Some([_, close]) = &syntax.block_comment
            && why.contains(close.as_str())
        {
            return Err(format!(
                "the reason holds `{close}`, which closes the comment"
            ));
        }
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        let line = finding.line() as usize;
        if !file_form
            && known.regions.iter().any(|r| r.language != language)
            && in_fence(&lines, line)
        {
            return Err(format!(
                "the finding is in code of another language than {language} embedded in the file: a comment there would be in the wrong syntax and show in the example"
            ));
        }
        let at = if file_form {
            let line = first_code_line(&before.project, Path::new(file), &text, Some(syntax));
            (line as usize - 1).min(lines.len())
        } else {
            line.checked_sub(1)
                .filter(|at| *at < lines.len())
                .ok_or("the finding has no line")?
        };
        if !file_form && syntax.line_comment.is_none() {
            starts_block(&lines, at)?;
        }
        let indent: String = if file_form {
            String::new()
        } else {
            lines[at]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect()
        };
        let tight = syntax
            .directive
            .clone()
            .filter(|d| Some(d.as_str()) == syntax.line_comment.as_deref());
        Ok(Self {
            line_end: if text.contains("\r\n") { "\r\n" } else { "\n" },
            text,
            comment,
            at,
            indent,
            tight,
        })
    }

    /// The lines of the directive: the comment, after a blank comment line
    /// when a doc comment directly above wants one.
    fn lines(&self, above: &[&str]) -> Vec<String> {
        let mut added = vec![format!("{}{}", self.indent, self.comment)];
        if let Some(token) = &self.tight
            && wants_blank(above, token)
        {
            added.insert(0, format!("{}{token}", self.indent));
        }
        added
    }
}

/// Directives that verified: what was written, the check with them in place
/// and how many other findings they allow.
pub(crate) struct Trial {
    pub(crate) written: Written,
    pub(crate) after: Outcome,
    pub(crate) also: usize,
}

/// What was written: the new text and, for each insertion, the first line
/// that moved down and by how many, and where the first directive is.
pub(crate) struct Written {
    pub(crate) text: String,
    pub(crate) moves: Vec<(u32, u32)>,
    pub(crate) line: u32,
}

/// What tells a finding apart across a run that inserted lines.
#[derive(PartialEq, Eq, Hash)]
struct Mark {
    rule: String,
    file: PathBuf,
    message: String,
    line: u32,
}

/// Suppresses `finding` in the code when its target can hold a directive and
/// the directive verifies; the file is written then. The answer says where
/// the suppression is. A finding the project no longer reports is an error:
/// a directive for it cannot be verified. With the answer come the findings
/// the directives allow once one is written, for [`remember_allowed`] after
/// the judgment is recorded.
pub(crate) fn place(
    session: &Session,
    finding: &FindingRecord,
    why: &str,
) -> Result<(Placed, Vec<Suppressed>)> {
    let refuse = |why| Ok((Placed::external(Some(why)), Vec::new()));
    let (engine, _) = session.engine()?;
    let before = engine.check_project(&[], &[])?;
    if !before
        .diagnostics
        .iter()
        .any(|d| d.fingerprint.as_str() == finding.fingerprint)
    {
        return Err(format!(
            "the finding {} is not reported by a check now, so a directive for it cannot be verified (run `lighthouse check`)",
            finding.fingerprint
        )
        .into());
    }
    let findings = [(finding, why)];
    let tried = narrowest(
        (&engine, &session.catalog, session.root.as_path()),
        (&before, &Overlays::new()),
        &findings,
    )?;
    match tried {
        Err(refused) => refuse(refused),
        Ok(trial) => {
            fs::write(session.root.join(&finding.path), &trial.written.text)?;
            let placed = Placed::written(&finding.path, trial.written.line, trial.also);
            Ok((placed, trial.after.suppressed.clone()))
        }
    }
}

/// The directives of `findings`, all in one file, written on top of `overlays`
/// (whose check is `before`), each in the narrowest form that verifies: at its
/// first form that can be written, and once more with the file form for those
/// that were not reached (all, when every one was). Else why the first trial
/// did not verify.
pub(crate) fn narrowest(
    (engine, catalog, root): (&Engine, &Catalog, &Path),
    (before, overlays): (&Outcome, &Overlays),
    findings: &[(&FindingRecord, &str)],
) -> std::result::Result<std::result::Result<Trial, String>, lighthouse_engine::Error> {
    let file = findings.first().map_or("", |(f, _)| f.path.as_str());
    let language = before.file(Path::new(file)).map_or("", |f| f.lang.as_str());
    let build = |at: usize, form| Target::build(engine, before, root, findings[at], form);
    let mut targets = Vec::with_capacity(findings.len());
    let mut wider = Vec::new();
    for (at, (finding, _)) in findings.iter().enumerate() {
        let forms = Form::of(catalog, finding, language);
        match build(at, forms[0]) {
            Ok(target) => {
                targets.push(target);
                wider.extend(forms.get(1).map(|form| (at, *form)));
            }
            Err(why) => match forms.get(1).map(|form| build(at, *form)) {
                Some(Ok(target)) => targets.push(target),
                _ => return Ok(Err(why)),
            },
        }
    }
    let held: Vec<&FindingRecord> = findings.iter().map(|(f, _)| *f).collect();
    let mut refused = None;
    loop {
        let mut reached = BTreeSet::new();
        let why = match write(&targets) {
            Ok(written) => {
                let mut overlays = overlays.clone();
                overlays.insert(file.into(), written.text.clone());
                let after = engine.check_overlaid(&[], &[], &overlays)?;
                match verdict((before, &after), &held, (file, &written.moves)) {
                    Ok(also) => {
                        return Ok(Ok(Trial {
                            written,
                            after,
                            also,
                        }));
                    }
                    Err(why) => {
                        let allowed = after.suppressed.iter();
                        reached
                            .extend(allowed.map(|s| s.diagnostic.fingerprint.as_str().to_owned()));
                        why
                    }
                }
            }
            Err(why) => why,
        };
        let refused = refused.get_or_insert(why);
        let all = wider
            .iter()
            .all(|(at, _)| reached.contains(&held[*at].fingerprint));
        let mut changed = false;
        for (at, form) in wider.drain(..) {
            if (all || !reached.contains(&held[at].fingerprint))
                && let Ok(target) = build(at, form)
            {
                targets[at] = target;
                changed = true;
            }
        }
        if !changed {
            return Ok(Err(std::mem::take(refused)));
        }
    }
}

/// Remembers the findings the directives in the code allow, once one has been
/// written, so that they are shown as allowed before a check records them.
pub(crate) fn remember_allowed(root: &Path, suppressed: &[Suppressed]) -> Result<()> {
    let Some(mut store) = Store::open_existing(root)? else {
        return Ok(());
    };
    let allowed: Vec<_> = suppressed
        .iter()
        .map(|s| (s.diagnostic.fingerprint.as_str(), allowance(s)))
        .collect();
    Ok(store.allow(&allowed)?)
}

/// The first finding of `after` that `before` did not report, once the lines
/// the directives moved are accounted for: `moves` has, for each file, the
/// first line that moved down and by how many.
pub(crate) fn appeared<'a>(
    before: &Outcome,
    after: &'a Outcome,
    moves: &BTreeMap<String, Vec<(u32, u32)>>,
) -> Option<&'a Diagnostic> {
    let moved = |d: &Diagnostic| {
        let file = d.file.to_string_lossy();
        let down = moves.get(file.as_ref()).map_or(&[][..], Vec::as_slice);
        key(d, (file.as_ref(), down))
    };
    let prints: HashSet<&str> = before
        .diagnostics
        .iter()
        .map(|d| d.fingerprint.as_str())
        .collect();
    let marks: HashSet<Mark> = before.diagnostics.iter().map(moved).collect();
    after
        .diagnostics
        .iter()
        .find(|a| !prints.contains(a.fingerprint.as_str()) && !marks.contains(&key(a, ("", &[]))))
}

/// `targets`, all in the same file, written into its text. Two directives
/// before the same line are refused: their order would be a guess.
fn write(targets: &[Target]) -> std::result::Result<Written, String> {
    let first = targets.first().ok_or("nothing to write")?;
    let lines: Vec<&str> = first.text.split_inclusive('\n').collect();
    let mut insertions: Vec<(usize, Vec<String>)> = targets
        .iter()
        .map(|t| (t.at, t.lines(&lines[..t.at])))
        .collect();
    insertions.sort_by_key(|(at, _)| *at);
    if insertions.windows(2).any(|pair| pair[0].0 == pair[1].0) {
        return Err(
            "two findings start at the same line, and their directives would compete for it"
                .to_owned(),
        );
    }
    let mut text = String::with_capacity(first.text.len() + 80 * insertions.len());
    let mut moves = Vec::new();
    let mut at_first = 0;
    let mut pending = insertions.iter().peekable();
    for (index, line) in lines
        .iter()
        .enumerate()
        .chain(std::iter::once((lines.len(), &"")))
    {
        while let Some((_, added)) = pending.next_if(|(at, _)| *at == index) {
            if index > 0 && !lines[index - 1].ends_with('\n') {
                text.push_str(first.line_end);
            }
            for added in added {
                text.push_str(added);
                text.push_str(first.line_end);
            }
            let from = u32::try_from(index).unwrap_or(0) + 1;
            if moves.is_empty() {
                at_first = from + u32::try_from(added.len() - 1).unwrap_or(0);
            }
            moves.push((from, u32::try_from(added.len()).unwrap_or(1)));
        }
        text.push_str(line);
    }
    Ok(Written {
        text,
        moves,
        line: at_first,
    })
}

/// What checking again with the directives in place says: every finding is
/// allowed, nothing else changed except findings of their rules the
/// directives reach as well (their number is the answer), and nothing new is
/// reported. `moved` is the file the directives went into and, for each, the
/// first line that moved down and by how many.
fn verdict(
    (before, after): (&Outcome, &Outcome),
    findings: &[&FindingRecord],
    moved: (&str, &[(u32, u32)]),
) -> std::result::Result<usize, String> {
    let held = |b: &Diagnostic, a: &Diagnostic| {
        b.fingerprint == a.fingerprint || key(b, moved) == key(a, (moved.0, &[]))
    };
    let removed: Vec<&Diagnostic> = before
        .diagnostics
        .iter()
        .filter(|b| !after.diagnostics.iter().any(|a| held(b, a)))
        .collect();
    if let Some(new) = after
        .diagnostics
        .iter()
        .find(|a| !before.diagnostics.iter().any(|b| held(b, a)))
    {
        return Err(format!(
            "the directive would make {} report at {}:{}: {}",
            new.rule_id,
            new.file.display(),
            new.span.start.line,
            new.message
        ));
    }
    let reached = |f: &FindingRecord| {
        removed
            .iter()
            .any(|d| d.fingerprint.as_str() == f.fingerprint)
    };
    if !findings.iter().all(|f| reached(f)) {
        return Err("the directive does not reach the finding".to_owned());
    }
    for d in &removed {
        let allowed = after.suppressed.iter().any(|a| held(d, &a.diagnostic));
        if !findings.iter().any(|f| f.rule == d.rule_id) || !allowed {
            return Err(format!(
                "the directive would also hide {} at {}:{}",
                d.rule_id,
                d.file.display(),
                d.span.start.line
            ));
        }
    }
    Ok(removed.len().saturating_sub(findings.len()))
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// Whether the 1-based `line` lies in a fenced code block of `lines` (after
/// its opening fence, up to and with its closing one), by the CommonMark
/// rule: a run of at least three backticks or tildes opens, a run of the
/// same character at least as long, and nothing else, closes.
fn in_fence(lines: &[&str], line: usize) -> bool {
    let mut open: Option<(char, usize)> = None;
    for (at, text) in lines.iter().enumerate().take(line) {
        if at + 1 == line {
            return open.is_some();
        }
        let text = text.trim_end();
        let indent = text.len() - text.trim_start_matches(' ').len();
        let rest = &text[indent..];
        let fence = rest.chars().next().filter(|c| matches!(c, '`' | '~'));
        let run = fence.map_or(0, |c| rest.chars().take_while(|x| *x == c).count());
        open = match open {
            Some((c, n)) if indent < 4 && fence == Some(c) && run >= n && rest.len() == run => None,
            Some(held) => Some(held),
            None if indent < 4 && run >= 3 => fence.map(|c| (c, run)),
            None => None,
        };
    }
    false
}

/// Whether the line at `at` starts a block of a block-only language: after a
/// blank line, or a heading or a list item. A paragraph's interior does not.
fn starts_block(lines: &[&str], at: usize) -> std::result::Result<(), String> {
    let text = lines[at].trim_start();
    let item = text.starts_with(['-', '*', '+']) && text[1..].starts_with(' ')
        || text.split_once(['.', ')']).is_some_and(|(n, rest)| {
            !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) && rest.starts_with(' ')
        });
    let heading = text.starts_with('#');
    let after_blank = at == 0 || lines[at - 1].trim().is_empty();
    if item || heading || after_blank {
        Ok(())
    } else {
        Err("the finding is inside a paragraph, where a comment line would split it".to_owned())
    }
}

/// Whether the doc comment directly above wants a blank comment line between
/// it and a directive: it has text, and does not end in directives.
fn wants_blank(above: &[&str], token: &str) -> bool {
    let group: Vec<&str> = above
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.starts_with(token))
        .collect();
    let directive = |line: &&str| {
        line.strip_prefix(token).is_some_and(|rest| {
            rest.split_once(':').is_some_and(|(name, _)| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric())
            })
        })
    };
    group.first().is_some_and(|last| !directive(last)) && group.iter().any(|l| !directive(l))
}

/// What tells a finding apart across a run that inserted lines in a file: the
/// rule, the place and the message, the line moved down by what was inserted
/// above it (`(file, [(first line moved, lines added)])`).
fn key(d: &Diagnostic, (file, moves): (&str, &[(u32, u32)])) -> Mark {
    let line = d.span.start.line;
    let down: u32 = if d.file == Path::new(file) {
        moves
            .iter()
            .filter(|(from, _)| line >= *from)
            .map(|(_, added)| added)
            .sum()
    } else {
        0
    };
    Mark {
        rule: d.rule_id.clone(),
        file: d.file.clone(),
        message: d.message.clone(),
        line: line + down,
    }
}

#[cfg(test)]
mod tests;
