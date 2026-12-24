//! What a reorder moves as one: the specs of a grouped declaration, and an
//! `impl` with the members it holds.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_model::{LineIndex, ucm::SymbolId};

use super::{Block, Lowerer, lines_of};

impl Lowerer<'_> {
    /// `blocks` as the reorder moves them, without those that stay. A declaration directly inside a `(`
    /// container is one of a grouped declaration, as Go's `const ( ... )`
    /// (providers of other languages report no symbol there). The specs of
    /// one are a single block, the declaration from its first line, with the
    /// comments that lead it, to its closing paren, put where its first spec
    /// is listed. The reorder is declined when the order would split it: its
    /// specs are not listed together and in file order, or one is not listed.
    /// One whose finding is hidden keeps the whole declaration where it is.
    pub(super) fn units(&self, blocks: Vec<Block>) -> Result<Vec<Block>, String> {
        let listed: BTreeSet<SymbolId> = blocks.iter().map(|b| b.symbol.id.clone()).collect();
        let held: BTreeMap<usize, String> = blocks
            .iter()
            .filter(|b| self.held.contains(&b.symbol.id))
            .filter_map(|b| Some((b.group.and(b.container)?, b.symbol.name.clone())))
            .collect();
        let mut units = Vec::new();
        let mut first: BTreeMap<usize, String> = BTreeMap::new();
        let mut previous: Option<(usize, usize, String)> = None;
        for block in blocks {
            let Some(open) = block.group.and(block.container) else {
                if !self.stays(&block.symbol.id) {
                    units.push(block);
                }
                previous = None;
                continue;
            };
            if let Some(held) = held.get(&open) {
                if !self.held.contains(&block.symbol.id) {
                    let why = format!(
                        "`{}` is declared together with `{held}`, whose finding is hidden, so they stay where they are",
                        block.symbol.name
                    );
                    self.left.borrow_mut().insert(block.symbol.id.clone(), why);
                }
                previous = None;
                continue;
            }
            let last = previous.replace((open, block.lines.start, block.symbol.name.clone()));
            let Some(head) = first.get(&open) else {
                first.insert(open, block.symbol.name.clone());
                units.push(self.unit(block, &listed)?);
                continue;
            };
            match last {
                Some((p, start, _)) if p == open && start < block.lines.start => {}
                Some((p, _, before)) if p == open => {
                    return Err(format!(
                        "`{}` and `{before}` of one grouped declaration are ordered against their file order; split it",
                        block.symbol.name
                    ));
                }
                _ => {
                    return Err(format!(
                        "`{}` is ordered apart from `{head}`, the first of its grouped declaration; split it",
                        block.symbol.name
                    ));
                }
            }
        }
        Ok(units)
    }

    /// `blocks` with each Rust `impl` that holds one of them, which no symbol
    /// stands for, put before the first of them as a block of its own: a type
    /// is then never moved past its `impl`. One that holds a hidden member
    /// stays where it is.
    pub(super) fn with_impls(&self, file: &Path, blocks: Vec<Block>) -> Result<Vec<Block>, String> {
        let text = self.sources.text(file)?;
        let containers = self.sources.containers(file)?;
        let held: BTreeSet<usize> = blocks
            .iter()
            .filter(|b| self.held.contains(&b.symbol.id))
            .filter_map(|b| b.container)
            .collect();
        let mut seen = held;
        let mut all = Vec::new();
        for block in blocks {
            let member = block.symbol.owner.is_some() && block.scope.is_none();
            let open = block.container.filter(|open| member && seen.insert(*open));
            if let Some((head, close)) = open.and_then(|open| containers.declaration(open))
                && is_impl(&text[head..open.unwrap_or(head)])
                && let Some(lines) = lines_of(&text, &(head..close + 1))
            {
                all.push(Block {
                    symbol: block.symbol.clone(),
                    carried: self.above(file, &text, lines.start, true)?..lines.end,
                    lines,
                    container: containers.at(head).open,
                    scope: None,
                    group: None,
                });
            }
            all.push(block);
        }
        Ok(all)
    }

    /// The grouped declaration `spec` is one of, in place of the spec, if it
    /// is one. Every symbol it holds must be `listed`: one the order does not
    /// mention would move with the unit unasked.
    fn unit(&self, spec: Block, listed: &BTreeSet<SymbolId>) -> Result<Block, String> {
        let (Some(open), Some(close)) = (spec.container, spec.group) else {
            return Ok(spec);
        };
        let file = &spec.symbol.file;
        let text = self.sources.text(file)?;
        let starts = self.starts(file)?;
        let index = LineIndex::over(&text, &starts);
        let loose = self.project.symbols_in(file).find(|s| {
            s.owner.is_none()
                && !listed.contains(&s.id)
                && self
                    .project
                    .place(&s.id)
                    .and_then(|place| index.range(place.span))
                    .is_some_and(|r| open < r.start && r.start < close)
        });
        if let Some(loose) = loose {
            return Err(format!(
                "`{}` of a grouped declaration is not ordered; it stays in place",
                loose.name
            ));
        }
        let line = text[..open].rfind('\n').map_or(0, |n| n + 1);
        let keyword = line + text[line..].len() - text[line..].trim_start().len();
        let head = self.above(file, &text, keyword, false)?;
        let lines = lines_of(&text, &(head..close + 1)).ok_or_else(|| {
            format!(
                "`{}` is one of a grouped declaration that shares its lines with other code",
                spec.symbol.name
            )
        })?;
        let container = self.sources.containers(file)?.at(open).open;
        Ok(Block {
            carried: self.above(file, &text, lines.start, true)?..lines.end,
            lines,
            container,
            group: None,
            ..spec
        })
    }
}

/// Whether `header`, up to its `{`, is that of an `impl`.
fn is_impl(header: &str) -> bool {
    header
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| word == "impl")
}
