//! Lowering: edit operations over code-model nodes become text edits, using
//! the extents and sites language providers report. A Move is a deletion of
//! one block of whole lines and an insertion of the same lines elsewhere, so
//! comments and formatting travel with the declaration as written.

use lighthouse_model::ucm::CodeModel;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::Range,
    path::{Component, Path, PathBuf},
    rc::Rc,
};

use lighthouse_model::{
    LineIndex, Position, Span, eol_of,
    ucm::{Comment, EditOp, Node, Owner, Symbol, SymbolId, SymbolKind},
};

use lighthouse_graph::Graph;
use lighthouse_plugin::Runtime;

use crate::Overlays;

use self::load_order::Placed;
use super::{
    edits::{TextEdit, apply, whole_lines, with_blank},
    scan::Containers,
};

mod host;
mod imports;
mod load_order;
mod relocate;
mod rename;
mod spacing;
mod survey;
mod units;

impl<'a> Sources<'a> {
    /// The texts of a round: the overlays, else the disk.
    pub(crate) fn new(root: &Path, project: &'a dyn CodeModel, overlays: &'a Overlays) -> Self {
        Self::reading(root, project, Reading::Round(overlays))
    }

    /// The texts the graph holds, each read recorded as a dependency of the
    /// query that asks.
    pub(crate) fn graph(root: &Path, project: &'a dyn CodeModel, graph: &'a Graph) -> Self {
        Self::reading(root, project, Reading::Graph(graph))
    }

    fn reading(root: &Path, project: &'a dyn CodeModel, reading: Reading<'a>) -> Self {
        Self {
            root: root.canonicalize().unwrap_or_else(|_| root.to_owned()),
            project,
            reading,
            texts: RefCell::default(),
            containers: RefCell::default(),
            starts: RefCell::default(),
        }
    }

    /// Why `file` may not be edited, if it may not.
    pub(crate) fn contain(&self, file: &Path) -> Result<(), String> {
        let shown = file.display();
        if file.is_absolute()
            || file
                .components()
                .any(|c| !matches!(c, Component::Normal(_)))
        {
            return Err(format!(
                "`{shown}` is not a relative, normalized project path"
            ));
        }
        match self.project.file(file) {
            None => return Err(format!("`{shown}` is not a file of the project")),
            Some(f) if f.generated => return Err(format!("`{shown}` is generated")),
            Some(_) => {}
        }
        let joined = self.root.join(file);
        match joined.canonicalize() {
            Ok(real) if real == joined => Ok(()),
            Ok(_) => Err(format!("`{shown}` is reached through a symlink")),
            Err(e) => Err(format!("`{shown}`: {e}")),
        }
    }

    pub(crate) fn text(&self, file: &Path) -> Result<Rc<String>, String> {
        if let Some(text) = self.texts.borrow().get(file) {
            return Ok(Rc::clone(text));
        }
        self.contain(file)?;
        let text = Rc::new(self.read(file)?);
        self.texts
            .borrow_mut()
            .insert(file.to_owned(), Rc::clone(&text));
        Ok(text)
    }

    fn read(&self, file: &Path) -> Result<String, String> {
        let shown = file.display();
        match &self.reading {
            Reading::Round(overlays) => match overlays.get(file) {
                Some(text) => Ok(text.clone()),
                None => {
                    fs::read_to_string(self.root.join(file)).map_err(|e| format!("{shown}: {e}"))
                }
            },
            Reading::Graph(graph) => {
                let runtime = Runtime::of(graph).map_err(|e| format!("{shown}: {e}"))?;
                let text = runtime
                    .text(graph, &lighthouse_spec::key(file))
                    .map_err(|e| format!("{shown}: {e}"))?;
                text.as_ref()
                    .clone()
                    .ok_or_else(|| format!("{shown}: is not text"))
            }
        }
    }

    pub(crate) fn containers(&self, file: &Path) -> Result<Rc<Containers>, String> {
        if let Some(found) = self.containers.borrow().get(file) {
            return Ok(Rc::clone(found));
        }
        let language = self.project.file(file).map_or("", |f| f.language.as_str());
        let built = Rc::new(Containers::new(&self.text(file)?, language));
        self.containers
            .borrow_mut()
            .insert(file.to_owned(), Rc::clone(&built));
        Ok(built)
    }
}

/// The order wanted of blocks of one container.
struct Order<'b> {
    wanted: Vec<&'b Block>,
    /// A reorder moves the fewest of them; moves move all that are not pinned.
    fewest: bool,
    /// The blank lines between what is put in.
    separation: usize,
}

/// A declaration located in its file: the symbol, the whole lines its extent
/// fills, the bracket it sits in, the declaration whose body it is in (a class
/// of a language that brackets nothing) and, for one of a parenthesized group,
/// where that closes.
struct Block {
    symbol: Symbol,
    lines: Range<usize>,
    /// What a move takes: the lines and the comments that stand free above
    /// them, which left behind would lead whatever follows.
    carried: Range<usize>,
    container: Option<usize>,
    scope: Option<SymbolId>,
    group: Option<usize>,
    /// Stays where it is while the others are put in order around it.
    pinned: bool,
}

impl<'a> Lowerer<'a> {
    pub(crate) fn new(
        project: &'a dyn CodeModel,
        sources: &'a Sources<'a>,
        complete: &'a dyn Fn(&str) -> bool,
    ) -> Self {
        Self {
            project,
            sources,
            complete,
            held: &[],
            left: RefCell::default(),
        }
    }

    /// The same, whose moves and reorders leave `held` where they are.
    pub(crate) fn holding(mut self, held: &'a [SymbolId]) -> Self {
        self.held = held;
        self
    }

    /// The declarations a move or a reorder left where they are, and
    /// why.
    pub(crate) fn into_left(self) -> BTreeMap<SymbolId, String> {
        self.left.into_inner()
    }

    /// The text edits of the operations of one fix, or why one cannot be
    /// lowered. Its moves are made together, over the file as it is.
    pub(crate) fn lower(&self, ops: &[EditOp]) -> Result<Vec<TextEdit>, String> {
        let moves: Vec<(&Node, &Node)> = ops
            .iter()
            .filter_map(|op| match op {
                EditOp::Move { node, after } => Some((node, after)),
                _ => None,
            })
            .collect();
        let mut edits = self
            .relocate(&moves)
            .map_err(|why| format!("move: {why}"))?;
        for op in ops {
            edits.extend(
                self.one(op)
                    .map_err(|why| format!("{}: {why}", op_name(op)))?,
            );
        }
        Ok(edits)
    }

    /// The text edits of one operation that is no move.
    fn one(&self, op: &EditOp) -> Result<Vec<TextEdit>, String> {
        match op {
            EditOp::Move { .. } => Ok(Vec::new()),
            EditOp::Delete { node } => self.delete(node),
            EditOp::Reorder { owner, order } => self.reorder(owner, order),
            EditOp::Rename { symbol, name } => self.rename(symbol, name),
            EditOp::DeleteRange { file, span } => {
                let text = self.sources.text(file)?;
                let range = LineIndex::new(&text)
                    .range(*span)
                    .ok_or_else(|| format!("{}: span is outside the file", file.display()))?;
                let range =
                    whole_lines(&text, &range).unwrap_or_else(|| trimmed_back(&text, range));
                Ok(vec![TextEdit::delete(file.clone(), range)])
            }
            EditOp::Replace { file, span, text } => {
                let source = self.sources.text(file)?;
                let range = LineIndex::new(&source)
                    .range(*span)
                    .ok_or_else(|| format!("{}: span is outside the file", file.display()))?;
                let text = self.hosted(file, &source, &range, text)?.into_owned();
                Ok(vec![TextEdit {
                    file: file.clone(),
                    range,
                    text,
                    rank: 0,
                }])
            }
        }
    }

    /// Removes a declaration. One spec of a parenthesized `const` group that a
    /// later spec depends on for its value (`iota`, or the expression it
    /// repeats) keeps its place as `_`, so that the specs after it keep their
    /// values; a spec that a later spec names cannot be removed.
    fn delete(&self, node: &Node) -> Result<Vec<TextEdit>, String> {
        let block = self.block(node)?;
        let file = block.symbol.file.clone();
        let text = self.sources.text(&file)?;
        if let (Some(open), Some(close)) = (block.container, block.group)
            && let Some(later) = const_later(&text, open, close, &block)
        {
            match later {
                Later::Independent => {}
                Later::Positional => return self.blank(&block, &text),
                Later::Named => {
                    return Err(format!(
                        "`{}` is named by a spec after it in its `const` group",
                        block.symbol.name
                    ));
                }
            }
        }
        let separation = self
            .survey(&file)?
            .separation(block.container, block.scope.as_ref());
        let range = with_blank(&text, block.lines.clone(), Some(separation));
        Ok(vec![TextEdit::delete(file, range)])
    }

    /// The edits that leave the spec of `block` in its place with the blank
    /// identifier for a name, and its leading comments gone.
    fn blank(&self, block: &Block, text: &str) -> Result<Vec<TextEdit>, String> {
        let symbol = &block.symbol;
        let at = self
            .project
            .place(&symbol.id)
            .map_or(Position { line: 1, col: 1 }, |place| place.span.start);
        let name = LineIndex::new(text)
            .range(Span {
                start: at,
                end: Position {
                    line: at.line,
                    col: at.col + u32::try_from(symbol.name.len()).unwrap_or(0),
                },
            })
            .filter(|range| text.get(range.clone()) == Some(symbol.name.as_str()))
            .ok_or_else(|| {
                format!(
                    "the name of `{}` is not where the provider says",
                    symbol.name
                )
            })?;
        let mut edits = Vec::new();
        if block.lines.start < name.start {
            let own_line = text[..name.start].rfind('\n').map_or(0, |n| n + 1);
            if block.lines.start < own_line {
                edits.push(TextEdit::delete(
                    symbol.file.clone(),
                    block.lines.start..own_line,
                ));
            }
        }
        edits.push(TextEdit {
            file: symbol.file.clone(),
            range: name,
            text: "_".to_owned(),
            rank: 0,
        });
        Ok(edits)
    }

    /// Puts the listed declarations in order, one container at a time, by
    /// moving the fewest of them: those that are out of order against the
    /// longest run that is already in order. What stays keeps its place, with
    /// the comments and blank lines around it.
    fn reorder(&self, owner: &Owner, order: &[Node]) -> Result<Vec<TextEdit>, String> {
        let mut blocks: Vec<Block> = order
            .iter()
            .map(|n| self.block(n))
            .collect::<Result<_, _>>()?;
        let listed = order.iter().filter_map(symbol_of).collect();
        for block in &mut blocks {
            let name = block.symbol.name.clone();
            if self.carry_impls(block, &name, &listed)? {
                let why = format!(
                    "an `impl` below `{name}` holds a member whose finding is hidden, so they stay where they are"
                );
                self.left.borrow_mut().insert(block.symbol.id.clone(), why);
            }
        }
        let Some(first) = blocks.first() else {
            return Err("nothing to reorder".to_owned());
        };
        let file = first.symbol.file.clone();
        let member = |b: &Block| match owner {
            Owner::File(path) => b.symbol.file == *path,
            Owner::Symbol(id) => b.symbol.owner.as_ref() == Some(id),
        };
        if blocks.iter().any(|b| b.symbol.file != file || !member(b)) {
            return Err("the declarations to reorder do not share the named owner".to_owned());
        }
        let text = self.sources.text(&file)?;
        self.split_off(&blocks);
        let impls = match owner {
            Owner::File(_) => self.impls(&file, &blocks)?,
            Owner::Symbol(_) => BTreeMap::new(),
        };
        let blocks = self.units(blocks, impls)?;
        let mut containers: BTreeMap<(Option<usize>, Option<&SymbolId>), Vec<&Block>> =
            BTreeMap::new();
        for block in &blocks {
            containers
                .entry((block.container, block.scope.as_ref()))
                .or_default()
                .push(block);
        }
        // Innermost first: a block that moves takes the edits made within it.
        let orders = containers
            .into_values()
            .rev()
            .map(|group| {
                let ids: Vec<&SymbolId> = group.iter().map(|b| &b.symbol.id).collect();
                let order = self.respecting(&file, &ids)?;
                let mut spans: Vec<_> = group.iter().map(|b| b.carried.clone()).collect();
                spans.sort_by_key(|span| span.start);
                Ok(Order {
                    wanted: order.into_iter().map(|n| group[n]).collect(),
                    fewest: true,
                    separation: spacing::separation(&text, &spans),
                })
            })
            .collect::<Result<_, String>>()?;
        self.arrange(&file, orders)
    }

    /// The edits that put the blocks of each of `orders`, a container of
    /// `file` each, in the order wanted: the fewest of them are moved for a
    /// reorder, and for moves every one that is not pinned.
    fn arrange(&self, file: &Path, orders: Vec<Order>) -> Result<Vec<TextEdit>, String> {
        let text = self.sources.text(file)?;
        let survey = self.survey(file)?;
        let mut edits = Vec::new();
        let mut places = Vec::new();
        for order in &orders {
            let mut current = order.wanted.clone();
            current.sort_by_key(|b| b.lines.start);
            if current
                .windows(2)
                .any(|w| w[0].lines.end > w[1].lines.start)
            {
                return Err("declarations to reorder overlap".to_owned());
            }
            // A test stays where it is before a declaration does, the tests
            // being the spec the file reads, unless an import follows it: the
            // declarations cannot go above that import, so the test goes below.
            let weights: Vec<usize> = current
                .iter()
                .map(|b| {
                    if b.pinned {
                        // More than all the others together.
                        return (current.len() + 1).pow(2);
                    }
                    let followed = survey
                        .imports
                        .iter()
                        .any(|(site, _)| site.start >= b.lines.end);
                    if b.symbol.kind == SymbolKind::Test && !followed {
                        current.len() + 1
                    } else {
                        1
                    }
                })
                .collect();
            let (moved, placed) = moves(&text, &current, order, &weights, &mut edits)?;
            edits.extend(moved);
            places.extend(placed);
        }
        let imports: Vec<_> = places
            .iter()
            .map(|p| (p.lines.start, p.at, p.module.clone()))
            .collect();
        self.keeps_imports(&survey.imports, &text, &imports)?;
        self.keeps_load_order(file, &text, &places)?;
        Ok(edits)
    }

    /// Leaves where it is each declaration of `blocks`, listed in the order
    /// wanted, that is to go before one of its owner in a block that opens
    /// earlier, as a method does in another `impl`: moving it within its own
    /// block would change the file and not bring it there.
    fn split_off(&self, blocks: &[Block]) {
        let mut earliest: BTreeMap<&SymbolId, &Block> = BTreeMap::new();
        for block in blocks.iter().rev() {
            let Some(owner) = &block.symbol.owner else {
                continue;
            };
            match earliest.get(owner) {
                Some(other) if other.container < block.container => {
                    let why = apart(&block.symbol.name, &other.symbol.name);
                    self.left.borrow_mut().insert(block.symbol.id.clone(), why);
                }
                _ => {
                    earliest.insert(owner, block);
                }
            }
        }
    }

    /// Whether a move or a reorder leaves `id` where it is.
    fn stays(&self, id: &SymbolId) -> bool {
        self.held.contains(id) || self.left.borrow().contains_key(id)
    }

    fn block(&self, node: &Node) -> Result<Block, String> {
        let Node::Symbol(id) = node else {
            return Err("only symbols can be moved or deleted, not modules".to_owned());
        };
        let symbol = self
            .project
            .symbol(id)
            .ok_or_else(|| format!("`{}` is not in the project", id.as_str()))?;
        let extent = self
            .project
            .place(id)
            .and_then(|place| place.extent)
            .ok_or_else(|| {
                format!(
                    "`{}` has no extent: its language provider does not report declaration extents",
                    symbol.name
                )
            })?;
        let text = self.sources.text(&symbol.file)?;
        let starts = self.starts(&symbol.file)?;
        let range = LineIndex::over(&text, &starts)
            .range(extent)
            .filter(|r| !r.is_empty())
            .ok_or_else(|| format!("the extent of `{}` is outside its file", symbol.name))?;
        let lines = lines_of(&text, &range).ok_or_else(|| {
            format!(
                "`{}` shares its lines with other code, so it cannot be moved on its own",
                symbol.name
            )
        })?;
        let container = self.sources.containers(&symbol.file)?.at(range.start);
        Ok(Block {
            symbol: symbol.clone(),
            carried: self.above(&symbol.file, &text, lines.start, true)?..lines.end,
            lines,
            container: container.open,
            scope: self.scope_of(symbol),
            group: container.group,
            pinned: false,
        })
    }

    /// The bracket the name of `symbol` sits in, which is known also for one
    /// that shares its lines with other code.
    fn container_of(&self, symbol: &Symbol) -> Result<Option<usize>, String> {
        let outside = || format!("`{}` has no place in its file", symbol.name);
        let place = self.project.place(&symbol.id).ok_or_else(outside)?;
        let text = self.sources.text(&symbol.file)?;
        let starts = self.starts(&symbol.file)?;
        let range = LineIndex::over(&text, &starts)
            .range(place.span)
            .ok_or_else(outside)?;
        Ok(self.sources.containers(&symbol.file)?.at(range.start).open)
    }

    /// `at`, moved up over the comments above it that have their lines to
    /// themselves; with `apart`, blank lines may set them apart.
    fn above(&self, file: &Path, text: &str, mut at: usize, apart: bool) -> Result<usize, String> {
        let starts = self.starts(file)?;
        let index = LineIndex::over(text, &starts);
        let mut head = at;
        for comment in self.project.comments_before(file, index.position(at)) {
            let Some(range) = index.range(comment.span) else {
                break;
            };
            let between = &text[range.end..head];
            if Comment::is_inner(&comment.text)
                || !between.trim().is_empty()
                || (!apart && between.matches('\n').count() > 1)
            {
                break;
            }
            head = range.start;
            let line = index.line_start(head);
            if text[line..head].trim().is_empty() {
                at = line;
            }
        }
        Ok(at)
    }

    /// The declaration whose extent holds `symbol`, if its owner is one: a
    /// class body is a scope in a language that does not bracket it, and a
    /// member of it never moves out to the file or to another class. A method
    /// declared apart from its owner (a Go receiver) is in the scope of the file.
    fn scope_of(&self, symbol: &Symbol) -> Option<SymbolId> {
        let owner = self.project.symbol(symbol.owner.as_ref()?)?;
        let within = self
            .project
            .place(&owner.id)
            .and_then(|place| place.extent)
            .zip(self.project.place(&symbol.id))
            .is_some_and(|(extent, at)| extent.start <= at.span.start && at.span.end <= extent.end);
        within.then(|| owner.id.clone())
    }

    /// Where the lines of `file` start, found once for all the operations on it.
    fn starts(&self, file: &Path) -> Result<Rc<Vec<usize>>, String> {
        if let Some(found) = self.sources.starts.borrow().get(file) {
            return Ok(Rc::clone(found));
        }
        let built = Rc::new(LineIndex::starts_of(&self.sources.text(file)?));
        self.sources
            .starts
            .borrow_mut()
            .insert(file.to_owned(), Rc::clone(&built));
        Ok(built)
    }
}

pub(crate) struct Lowerer<'a> {
    project: &'a dyn CodeModel,
    sources: &'a Sources<'a>,
    /// Whether the provider of a language declares `complete-references`.
    complete: &'a dyn Fn(&str) -> bool,
    /// The declarations a move or a reorder is not to move: a finding about each is
    /// hidden.
    held: &'a [SymbolId],
    /// Those a move or a reorder left where they are, and why.
    left: RefCell<BTreeMap<SymbolId, String>>,
}

/// The texts of the files an operation touches: the overlay of the round, else
/// the disk. Every file is checked first: relative and normalized, a
/// non-generated file of the project, and reached through no symlink.
pub(crate) struct Sources<'a> {
    root: PathBuf,
    project: &'a dyn CodeModel,
    reading: Reading<'a>,
    texts: RefCell<BTreeMap<PathBuf, Rc<String>>>,
    containers: RefCell<BTreeMap<PathBuf, Rc<Containers>>>,
    starts: RefCell<BTreeMap<PathBuf, Rc<Vec<usize>>>>,
}

/// Where the text of a file is read from.
enum Reading<'a> {
    /// The overlays of the round, else the disk.
    Round(&'a Overlays),
    /// The graph, which records the file as read.
    Graph(&'a Graph),
}

/// What the specs of a `const` group after one that is removed need of it.
enum Later {
    /// Nothing: they give their own values.
    Independent,
    /// Its place, for the `iota` they count with or the expression they repeat.
    Positional,
    /// Its name, which they spell.
    Named,
}

/// What is put at one anchor: the whole lines of each block, and the lines
/// and module each comes from.
#[derive(Default)]
struct Put {
    bodies: Vec<String>,
    from: Vec<(Range<usize>, String)>,
}

/// The whole lines `range` fills, or `None` when other code shares them.
fn lines_of(text: &str, range: &Range<usize>) -> Option<Range<usize>> {
    let start = text[..range.start].rfind('\n').map_or(0, |n| n + 1);
    let end = line_end_after(text, range.end);
    let shares = !text[start..range.start].trim().is_empty() || code_follows(&text[range.end..end]);
    (!shares).then_some(start..end)
}

/// The end of the line that holds the end of a range: just past the newline
/// that closes it, or the end of the text. Never slices inside a character.
fn line_end_after(text: &str, end: usize) -> usize {
    if end > 0 && text.as_bytes()[end - 1] == b'\n' {
        return end;
    }
    text[end..].find('\n').map_or(text.len(), |n| end + n + 1)
}

/// Whether the rest of a line holds code: anything but whitespace, a line
/// comment, or one block comment that closes at the end of the line.
fn code_follows(rest: &str) -> bool {
    let rest = rest.trim();
    if rest.is_empty() || rest.starts_with("//") || rest.starts_with('#') {
        return false;
    }
    !(rest.starts_with("/*") && rest.find("*/") == rest.len().checked_sub(2))
}

fn op_name(op: &EditOp) -> &'static str {
    match op {
        EditOp::Move { .. } => "move",
        EditOp::Delete { .. } => "delete",
        EditOp::Reorder { .. } => "reorder",
        EditOp::Rename { .. } => "rename",
        EditOp::DeleteRange { .. } => "delete_range",
        EditOp::Replace { .. } => "replace",
    }
}

fn symbol_of(node: &Node) -> Option<&SymbolId> {
    match node {
        Node::Symbol(id) => Some(id),
        Node::Module(_) => None,
    }
}

/// Why `a` is not put next to `b`.
fn apart(a: &str, b: &str) -> String {
    format!(
        "`{a}` and `{b}` are not in the same block, so moving one next to the other would change what it belongs to"
    )
}

/// The edits that move the blocks of `current` (in file order) that do not stay:
/// each is removed and put after the block that precedes it in the order wanted,
/// or before the first block that stays when none does.
/// Also the offsets each moved block comes from and goes to, with its module.
fn moves(
    text: &str,
    current: &[&Block],
    order: &Order,
    weights: &[usize],
    within: &mut Vec<TextEdit>,
) -> Result<(Vec<TextEdit>, Vec<Placed>), String> {
    let Some(kept) = staying(current, order, weights) else {
        return Ok((Vec::new(), Vec::new()));
    };
    let puts = puts(text, &order.wanted, &kept, within)?;
    let file = &current[0].symbol.file;
    let removed = removals(text, current, &kept, order.separation);
    let mut edits: Vec<TextEdit> = removed
        .iter()
        .map(|range| TextEdit::delete(file.clone(), range.clone()))
        .collect();
    let first_kept = current.iter().find(|b| kept.contains(&b.symbol.id));
    let mut placed = Vec::new();
    for (after, put) in puts {
        let Some(&beside) = after
            .and_then(|id| current.iter().find(|b| b.symbol.id == *id))
            .or(first_kept)
        else {
            continue;
        };
        let at = match after {
            Some(_) => after_end(beside, &removed),
            None => beside.carried.start,
        };
        let inserted = match after {
            Some(_) => spacing::after(text, at, order.separation, &put.bodies, eol_of(text)),
            None => spacing::before(order.separation, &put.bodies, eol_of(text)),
        };
        let rank = put.from.iter().map(|(lines, _)| lines.start).min();
        let edit = TextEdit::insert_from(file.clone(), at, inserted, rank.unwrap_or(0));
        edits.push(edit);
        placed.extend(placed_at(at, put.from));
    }
    Ok((edits, placed))
}

/// What is put in, by the block that stays and it follows; `None` for what
/// goes before the first that stays.
fn puts<'b>(
    text: &str,
    wanted: &[&'b Block],
    kept: &BTreeSet<&SymbolId>,
    within: &mut Vec<TextEdit>,
) -> Result<BTreeMap<Option<&'b SymbolId>, Put>, String> {
    let mut after: Option<&Block> = None;
    let mut puts: BTreeMap<Option<&SymbolId>, Put> = BTreeMap::new();
    for &block in wanted {
        if kept.contains(&block.symbol.id) {
            after = Some(block);
            continue;
        }
        let Put { bodies, from } = puts.entry(after.map(|a| &a.symbol.id)).or_default();
        from.push((block.lines.clone(), block.symbol.id.module().to_owned()));
        bodies.push(body_of(text, block, within)?);
    }
    Ok(puts)
}

/// Where each block that goes in at `at` came from, in the order put.
fn placed_at(at: usize, from: Vec<(Range<usize>, String)>) -> impl Iterator<Item = Placed> {
    let from = from.into_iter().enumerate();
    from.map(move |(seq, (lines, module))| Placed {
        lines,
        at,
        seq,
        module,
    })
}

/// The blocks of `current` that stay where they are, or `None` when nothing is
/// to move: all of them stay, or one that must stay is out of order, which
/// leaves its container alone.
fn staying<'b>(
    current: &[&'b Block],
    order: &Order,
    weights: &[usize],
) -> Option<BTreeSet<&'b SymbolId>> {
    let stays = if order.fewest {
        let wanted = order.wanted.iter().enumerate();
        let rank: BTreeMap<&SymbolId, usize> = wanted.map(|(n, b)| (&b.symbol.id, n)).collect();
        let ranks: Vec<usize> = current.iter().map(|b| rank[&b.symbol.id]).collect();
        heaviest_run(&ranks, weights)
    } else {
        (0..current.len()).filter(|&n| current[n].pinned).collect()
    };
    let unmet = (0..current.len()).any(|n| current[n].pinned && !stays.contains(&n));
    (stays.len() < current.len() && !unmet)
        .then(|| stays.iter().map(|&n| &current[n].symbol.id).collect())
}

/// The lines `block` takes along, with the edits made `within` them applied,
/// which are taken out of it.
fn body_of(text: &str, block: &Block, within: &mut Vec<TextEdit>) -> Result<String, String> {
    let carried = &block.carried;
    let (inner, rest): (Vec<_>, Vec<_>) = std::mem::take(within)
        .into_iter()
        .partition(|e| carried.start <= e.range.start && e.range.end <= carried.end);
    *within = rest;
    let inner: Vec<TextEdit> = inner
        .into_iter()
        .map(|mut e| {
            e.range = e.range.start - carried.start..e.range.end - carried.start;
            e
        })
        .collect();
    let mut body = apply(&text[carried.clone()], &inner.iter().collect::<Vec<_>>())?;
    if !body.ends_with('\n') {
        body.push_str(eol_of(text));
    }
    Ok(body)
}

/// What the blocks of `current` that are not `kept` leave behind, in file
/// order: runs apart from each other.
fn removals(
    text: &str,
    current: &[&Block],
    kept: &BTreeSet<&SymbolId>,
    separation: usize,
) -> Vec<Range<usize>> {
    let moved = current
        .iter()
        .filter(|b| !kept.contains(&b.symbol.id))
        .map(|b| b.carried.clone())
        .collect();
    joined(text, moved)
        .into_iter()
        .map(|range| with_blank(text, range, Some(separation)))
        .collect()
}

/// Where what goes after `beside` is put in. The last block of a file that has
/// no line end takes the line end before it with it: it then goes in before
/// that.
fn after_end(beside: &Block, removed: &[Range<usize>]) -> usize {
    let end = beside.lines.end;
    let next = removed.partition_point(|r| r.start + 1 < end);
    let taken = removed
        .get(next)
        .is_some_and(|r| r.start + 1 == end && r.end > end);
    if taken { end - 1 } else { end }
}

/// `ranges`, in file order, with those that only blank lines separate made one:
/// each blank line is then taken once, by the deletion of the run it belongs to.
fn joined(text: &str, ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for range in ranges {
        match runs.last_mut() {
            Some(run) if text[run.end..range.start].trim().is_empty() => run.end = range.end,
            _ => runs.push(range),
        }
    }
    runs
}

/// The indices of a strictly increasing subsequence of `ranks` that weighs the
/// most by `weights`, the last when several do.
fn heaviest_run(ranks: &[usize], weights: &[usize]) -> Vec<usize> {
    // A Fenwick tree over the ranks holds, per prefix, the heaviest run that
    // ends in it as (weight, index); `back[n]` is the index before `n` in its run.
    let mut tree: Vec<Option<(usize, usize)>> = vec![None; ranks.iter().max().map_or(0, |m| m + 2)];
    let mut back: Vec<Option<usize>> = Vec::with_capacity(ranks.len());
    let mut total: Vec<usize> = Vec::with_capacity(ranks.len());
    for (n, &rank) in ranks.iter().enumerate() {
        let mut best: Option<(usize, usize)> = None;
        let mut at = rank;
        while at > 0 {
            best = best.max(tree[at]);
            at &= at - 1;
        }
        let (below, from) = best.map_or((0, None), |(w, i)| (w, Some(i)));
        back.push(from);
        total.push(below + weights[n].max(1));
        let mut at = rank + 1;
        while at < tree.len() {
            if tree[at].is_none_or(|(w, _)| w <= total[n]) {
                tree[at] = Some((total[n], n));
            }
            at += at.isolate_lowest_one();
        }
    }
    let mut run = Vec::new();
    let mut at = (0..ranks.len()).max_by_key(|&n| (total[n], n));
    while let Some(n) = at {
        run.push(n);
        at = back[n];
    }
    run.reverse();
    run
}

#[cfg(test)]
mod tests;

/// `range` with the spaces and tabs before it included, for a deletion that
/// leaves other text on its line.
fn trimmed_back(text: &str, range: Range<usize>) -> Range<usize> {
    let kept = text[..range.start].trim_end_matches([' ', '\t']).len();
    kept..range.end
}

/// What the specs after the spec of `removed` in its `const` group need of it;
/// `None` for a group that is not a `const` group or has no spec after it. A
/// spec after it depends on its place when `iota` is in the expression it
/// gives or repeats, and on the spec itself when it repeats the expression
/// that one gives.
fn const_later(text: &str, open: usize, close: usize, removed: &Block) -> Option<Later> {
    if !text[..open].trim_end().ends_with("const") {
        return None;
    }
    let specs = |from: usize, to: usize| -> Vec<&str> {
        text.get(from..to)
            .into_iter()
            .flat_map(str::lines)
            .map(|line| line.split("//").next().unwrap_or_default().trim())
            .filter(|line| !line.is_empty() && !line.starts_with("/*") && !line.starts_with('*'))
            .collect()
    };
    let before = specs(open + 1, removed.lines.start);
    let own = specs(removed.lines.start, removed.lines.end);
    let later = specs(removed.lines.end, close);
    if later.is_empty() {
        return None;
    }
    if later
        .iter()
        .any(|spec| has_word(spec, &removed.symbol.name))
    {
        return Some(Later::Named);
    }
    // The expression a spec gives or repeats, with whether it has `iota` and
    // whether the removed spec gives it.
    let expression = |spec: &str| spec.split_once('=').map(|(_, rhs)| has_word(rhs, "iota"));
    let mut governing = (false, false);
    for spec in &before {
        if let Some(iota) = expression(spec) {
            governing = (iota, false);
        }
    }
    if let Some(iota) = own.first().and_then(|spec| expression(spec)) {
        governing = (iota, true);
    }
    for spec in &later {
        match expression(spec) {
            Some(iota) => governing = (iota, false),
            None if governing.1 => return Some(Later::Positional),
            None => {}
        }
        if governing.0 {
            return Some(Later::Positional);
        }
    }
    Some(Later::Independent)
}

/// Whether `word` occurs in `text` as a whole word.
fn has_word(text: &str, word: &str) -> bool {
    text.split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .any(|found| found == word)
}
