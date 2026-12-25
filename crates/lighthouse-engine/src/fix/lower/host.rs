//! What a host writes before each line of a region: a rule writes the code of
//! the region, and the text goes into the host's file.

use std::{borrow::Cow, ops::Range, path::Path};

use lighthouse_model::LineIndex;

use super::{Lowerer, line_end_after};

impl Lowerer<'_> {
    /// `text` as it is written over `range` of `source`, the text of `file`:
    /// in a region of a host, every line with what stands before the
    /// declaration of the region that holds the range. Refused when that is
    /// more than indentation and quote marks, or no declaration says what it
    /// is.
    pub(super) fn hosted<'t>(
        &self,
        file: &Path,
        source: &str,
        range: &Range<usize>,
        text: &'t str,
    ) -> Result<Cow<'t, str>, String> {
        let Some(host) = self.project.file(file) else {
            return Ok(text.into());
        };
        let embeds = host.regions.iter().any(|r| r.language != host.language);
        if !embeds || !text.contains('\n') {
            return Ok(text.into());
        }
        let starts = self.starts(file)?;
        let index = LineIndex::over(source, &starts);
        let line_of = |at: usize| source[..at].rfind('\n').map_or(0, |n| n + 1);
        let declaration = self
            .project
            .symbols_in(file)
            .filter_map(|s| Some((s, self.project.language_of(s)?)))
            .filter(|(_, language)| *language != host.language)
            .filter_map(|(s, language)| {
                let extent = index.range(self.project.place(&s.id)?.extent?)?;
                let holds = line_of(extent.start) <= range.start
                    && range.end <= line_end_after(source, extent.end);
                holds.then_some((extent.start, language))
            })
            .min();
        let shown = file.display();
        let Some((at, language)) = declaration else {
            return Err(format!(
                "{shown}: no declaration of a region holds the place, so what the host writes before each line is not known"
            ));
        };
        if host
            .regions
            .iter()
            .any(|r| r.folded && r.language == language)
        {
            return Err(format!(
                "{shown}: the host folds the lines of a region or writes them otherwise, so text of several lines cannot be written into it"
            ));
        }
        let prefix = &source[line_of(at)..at];
        if !prefix.chars().all(|c| c == '>' || c.is_whitespace()) {
            return Err(format!(
                "{shown}: the region starts inside a line, so text of several lines cannot be written into it"
            ));
        }
        Ok(prefixed(source, range, text, prefix).into())
    }
}

/// `text` with `prefix` before each line that starts one of the file: not the
/// first when it goes within a line, nor the last when it is empty and the
/// text ends where a line does.
fn prefixed(source: &str, range: &Range<usize>, text: &str, prefix: &str) -> String {
    let starts_line = |at: usize| at == 0 || source[..at].ends_with('\n');
    let last = text.split('\n').count() - 1;
    let lines = text.split('\n').enumerate().map(|(n, line)| {
        let written_before = n == 0 && !starts_line(range.start);
        let after_the_text = n == last && line.is_empty() && starts_line(range.end);
        if written_before || after_the_text {
            return line.to_owned();
        }
        let blank = n != last && line.trim_end_matches('\r').is_empty();
        let prefix = if blank { prefix.trim_end() } else { prefix };
        format!("{prefix}{line}")
    });
    lines.collect::<Vec<_>>().join("\n")
}
