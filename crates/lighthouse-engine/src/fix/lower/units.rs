//! What a reorder moves as one: the specs of a grouped declaration, and an
//! `impl` with the members it holds.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_model::{LineIndex, ucm::SymbolId};

use super::{Block, Lowerer, lines_of};

impl Lowerer<'_> {
    /// `blocks` as the reorder moves them, without those that stay and with
    /// the `impls` in their places. A declaration directly inside a `(`
    /// container is one of a grouped declaration, as Go's `const ( ... )`
    /// (providers of other languages report no symbol there). The specs of
    /// one are a single block, the declaration from its first line, with the
    /// comments that lead it, to its closing paren, put where its first spec
    /// is listed. The reorder is declined when the order would split it: its
    /// specs are not listed together and in file order, or one is not listed.
    /// One whose finding is hidden keeps the whole declaration where it is.
    pub(super) fn units(
        &self,
        blocks: Vec<Block>,
        mut impls: BTreeMap<usize, Block>,
    ) -> Result<Vec<Block>, String> {
        let listed: BTreeSet<SymbolId> = blocks.iter().map(|b| b.symbol.id.clone()).collect();
        let held: BTreeMap<usize, String> = blocks
            .iter()
            .filter(|b| self.held.contains(&b.symbol.id))
            .filter_map(|b| Some((b.group.and(b.container)?, b.symbol.name.clone())))
            .collect();
        let mut units = Vec::new();
        let mut first: BTreeMap<usize, String> = BTreeMap::new();
        let mut previous: Option<(usize, usize, String)> = None;
        for (at, block) in blocks.into_iter().enumerate() {
            units.extend(impls.remove(&at));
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

    /// The Rust `impl` blocks that hold one of `blocks`, which no symbol
    /// stands for, by the position of the block each goes before: the first of
    /// its members that moves, else its first. One that holds a hidden member,
    /// or whose members all stay, stays itself. A type is then never moved
    /// past its `impl`.
    pub(super) fn impls(
        &self,
        file: &Path,
        blocks: &[Block],
    ) -> Result<BTreeMap<usize, Block>, String> {
        let text = self.sources.text(file)?;
        let containers = self.sources.containers(file)?;
        let held: BTreeSet<Option<usize>> = self
            .held
            .iter()
            .filter_map(|id| self.project.symbol(id))
            .filter(|s| s.file == *file)
            .map(|s| self.container_of(s))
            .collect::<Result<_, _>>()?;
        let mut members: BTreeMap<usize, (usize, bool)> = BTreeMap::new();
        for (at, block) in blocks.iter().enumerate() {
            let Some(open) = block
                .container
                .filter(|_| block.symbol.owner.is_some() && block.scope.is_none())
            else {
                continue;
            };
            let moves = !self.stays(&block.symbol.id);
            let (first, any) = members.entry(open).or_insert((at, moves));
            if moves && !*any {
                (*first, *any) = (at, true);
            }
        }
        let listed = blocks.iter().map(|b| &b.symbol.id).collect();
        let mut found = BTreeMap::new();
        for (open, (at, moves)) in members {
            let Some((head, close)) = containers.declaration(open) else {
                continue;
            };
            if !is_impl(&text[head..open]) {
                continue;
            }
            let Some(lines) = lines_of(&text, &(head..close + 1)) else {
                continue;
            };
            let mut block = Block {
                symbol: blocks[at].symbol.clone(),
                carried: self.above(file, &text, lines.start, true)?..lines.end,
                lines,
                container: containers.at(head).open,
                scope: None,
                group: None,
                pinned: !moves || held.contains(&Some(open)),
            };
            if let Some(owner) = &blocks[at].symbol.owner {
                let name = owner.qualified().rsplit("::").next().unwrap_or_default();
                block.pinned |= self.carry_impls(&mut block, name, &listed)?;
            }
            found.insert(at, block);
        }
        Ok(found)
    }

    /// Extends `block`, the declaration of the type `name` or a block of its
    /// members, over each `impl` of it that follows right below and holds none
    /// of the `listed`, such as `impl Marker for Row {}`: it then moves with
    /// the type, and nothing is put between them. Says whether it stopped at
    /// one that holds a member whose finding is hidden, which stays.
    pub(super) fn carry_impls(
        &self,
        block: &mut Block,
        name: &str,
        listed: &BTreeSet<&SymbolId>,
    ) -> Result<bool, String> {
        let file = block.symbol.file.clone();
        let text = self.sources.text(&file)?;
        let containers = self.sources.containers(&file)?;
        let starts = self.starts(&file)?;
        let index = LineIndex::over(&text, &starts);
        loop {
            let head = code_after(&text, block.lines.end);
            let Some((open, close)) = containers.body(&text, head) else {
                break;
            };
            if containers.at(head).open != block.container || !implements(&text[head..open], name) {
                break;
            }
            let within: Vec<&SymbolId> = self
                .project
                .symbols_in(&file)
                .filter(|s| {
                    self.project
                        .place(&s.id)
                        .and_then(|place| index.range(place.span))
                        .is_some_and(|r| head <= r.start && r.start < close)
                })
                .map(|s| &s.id)
                .collect();
            if within.iter().any(|id| listed.contains(id)) {
                break;
            }
            if within.iter().any(|id| self.held.contains(id)) {
                return Ok(true);
            }
            let Some(lines) = lines_of(&text, &(head..close + 1)) else {
                break;
            };
            block.lines.end = lines.end;
            block.carried.end = lines.end;
        }
        Ok(false)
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

/// Where the code at or after `from` starts, past blank lines and comments.
fn code_after(text: &str, mut from: usize) -> usize {
    loop {
        let rest = &text[from..];
        let code = rest.trim_start();
        from += rest.len() - code.len();
        let comment = if code.starts_with("//") {
            code.find('\n')
        } else if code.starts_with("/*") {
            code.find("*/").map(|end| end + 2)
        } else {
            None
        };
        match comment {
            Some(length) => from += length,
            None => return from,
        }
    }
}

/// Whether `header`, up to its `{`, is that of an `impl` of the type `name`.
fn implements(header: &str, name: &str) -> bool {
    let lines: Vec<&str> = header
        .lines()
        .map(str::trim)
        .skip_while(|line| line.starts_with("#[") || line.starts_with("//"))
        .collect();
    let item = lines.join(" ");
    let item = item.strip_prefix("unsafe ").unwrap_or(&item);
    let Some(rest) = item
        .strip_prefix("impl")
        .filter(|rest| rest.starts_with(['<', ' ']))
    else {
        return false;
    };
    let rest = rest.split(" where ").next().unwrap_or_default();
    let target = rest.rsplit(" for ").next().unwrap_or_default();
    target
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| word == name)
}
