//! The moves of one fix, made together: a declaration goes after another, which
//! may move itself and takes along what goes after it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

use lighthouse_model::ucm::{Node, SymbolId, SymbolKind};

use super::{Block, Lowerer, Order, TextEdit, apart};

/// The declarations of a scope that move and those they go after, by where they
/// stand.
#[derive(Default)]
struct Siblings {
    blocks: BTreeMap<usize, Block>,
    /// What moves, by what it goes after.
    followers: BTreeMap<usize, BTreeSet<usize>>,
    /// How many each that moves goes after.
    waiting: BTreeMap<usize, usize>,
}

impl Siblings {
    fn add(&mut self, moved: Block, target: Block) {
        let (at, after) = (moved.lines.start, target.lines.start);
        if self.followers.entry(after).or_default().insert(at) {
            *self.waiting.entry(at).or_default() += 1;
        }
        self.blocks.insert(at, moved);
        self.blocks.entry(after).or_insert(target);
    }

    /// The blocks in the order wanted: each that moves right after the last of
    /// those it goes after, the others as they stand. One that goes after
    /// declarations that go after one another has no place and is left out.
    fn order(&self) -> Vec<&Block> {
        let mut waiting = self.waiting.clone();
        let stays = self.blocks.keys().filter(|at| !waiting.contains_key(at));
        let mut next: Vec<usize> = stays.rev().copied().collect();
        let mut out = Vec::with_capacity(self.blocks.len());
        while let Some(at) = next.pop() {
            out.push(&self.blocks[&at]);
            for follower in self.followers.get(&at).into_iter().flatten().rev() {
                let left = waiting.entry(*follower).or_default();
                *left -= 1;
                if *left == 0 {
                    next.push(*follower);
                }
            }
        }
        out
    }
}

/// The siblings of each scope of a file, by the bracket and the declaration they
/// are in.
type Scopes = BTreeMap<(Option<usize>, Option<SymbolId>), Siblings>;

impl Lowerer<'_> {
    /// The edits of `moves`, each of a declaration to right after another. One
    /// that goes after several comes after the last of them. One whose finding
    /// is hidden stays; one that cannot move stays too, and `left` says why, or
    /// the error when it is the only one.
    pub(super) fn relocate(&self, moves: &[(&Node, &Node)]) -> Result<Vec<TextEdit>, String> {
        let mut accepted = Vec::new();
        for &(node, target) in moves {
            if matches!(node, Node::Symbol(id) if self.held.contains(id)) {
                continue;
            }
            match (self.siblings(node, target), node) {
                (Ok(blocks), _) => accepted.push(blocks),
                (Err(why), Node::Symbol(id)) if moves.len() > 1 => {
                    self.left.borrow_mut().insert(id.clone(), why);
                }
                (Err(why), _) => return Err(why),
            }
        }
        // Only now: one that cannot go after all it is to go after stays.
        let mut files: BTreeMap<PathBuf, Scopes> = BTreeMap::new();
        for (moved, target) in accepted {
            if self.stays(&moved.symbol.id) {
                continue;
            }
            files
                .entry(moved.symbol.file.clone())
                .or_default()
                .entry((moved.container, moved.scope.clone()))
                .or_default()
                .add(moved, target);
        }
        let mut edits = Vec::new();
        for (file, scopes) in &mut files {
            let survey = self.survey(file)?;
            for siblings in scopes.values_mut() {
                for (at, block) in &mut siblings.blocks {
                    block.pinned = !siblings.waiting.contains_key(at);
                }
            }
            // Innermost first: a block that moves takes the edits made within it.
            let orders = scopes.iter().rev().map(|((container, scope), siblings)| {
                let wanted = siblings.order();
                self.leave_circular(siblings, &wanted);
                Order {
                    wanted,
                    fewest: false,
                    separation: survey.separation(*container, scope.as_ref()),
                }
            });
            edits.extend(self.arrange(file, orders.collect())?);
        }
        Ok(edits)
    }

    /// Says why each block of `siblings` that `wanted` has no place for stays.
    fn leave_circular(&self, siblings: &Siblings, wanted: &[&Block]) {
        if wanted.len() == siblings.blocks.len() {
            return;
        }
        let placed: BTreeSet<usize> = wanted.iter().map(|b| b.lines.start).collect();
        for (_, block) in siblings
            .blocks
            .iter()
            .filter(|(at, _)| !placed.contains(at))
        {
            let name = &block.symbol.name;
            let why = format!("`{name}` goes after declarations that go after one another");
            self.left.borrow_mut().insert(block.symbol.id.clone(), why);
        }
    }

    /// The declaration `node` and the one it goes after, or why it cannot.
    fn siblings(&self, node: &Node, target: &Node) -> Result<(Block, Block), String> {
        let (mut moved, mut after) = (self.block(node)?, self.block(target)?);
        let listed: BTreeSet<SymbolId> = [&moved, &after].map(|b| b.symbol.id.clone()).into();
        let listed = listed.iter().collect();
        for block in [&mut moved, &mut after] {
            let name = block.symbol.name.clone();
            self.carry_impls(block, &name, &listed)?;
        }
        let name = &moved.symbol.name;
        if after.symbol.file != moved.symbol.file {
            return Err("moving a declaration to another file is not supported".to_owned());
        }
        if moved.symbol.id == after.symbol.id {
            return Err("a declaration cannot be moved after itself".to_owned());
        }
        if moved.group.is_some() || after.group.is_some() {
            return Err(format!(
                "`{name}` is one of a parenthesized group, whose order is part of its meaning"
            ));
        }
        if moved.container != after.container || moved.scope != after.scope {
            return Err(apart(name, &after.symbol.name));
        }
        if self.has_block_apart(&moved)? {
            return Err(format!(
                "a block of its own holds members of `{name}`, which would not follow it"
            ));
        }
        Ok((moved, after))
    }

    /// Whether a block beside the type `block` holds a member of it, as an
    /// `impl` does, whether or not the member could be moved on its own.
    fn has_block_apart(&self, block: &Block) -> Result<bool, String> {
        if block.symbol.kind != SymbolKind::Type {
            return Ok(false);
        }
        let owner = Some(&block.symbol.id);
        for member in self.project.symbols_in(&block.symbol.file) {
            if member.owner.as_ref() == owner
                && self.scope_of(member).is_none()
                && self.container_of(member)? != block.container
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
