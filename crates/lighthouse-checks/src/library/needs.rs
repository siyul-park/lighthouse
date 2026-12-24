//! What the expressions of a check ask for, found from their syntax trees.

use std::{collections::BTreeSet, sync::Arc};

use cel::{
    Program,
    common::ast::{
        ComprehensionExpr, Expr, IdedExpr, LiteralValue,
        operators::{INDEX, OPT_INDEX, OPT_SELECT},
    },
};
use lighthouse_plugin::{Level, Reads};
use lighthouse_spec::{
    Anchor, Env, Languages, Origin, Origins, PARAMS, SharedProgram, SubjectKind, TemplatePart,
    rooted_in,
};

/// How many hops from the node of a check a read may reach: the depth
/// `graph.reach` is called with where the rules follow calls.
pub(crate) const MAX_HOPS: usize = 8;

/// The field of a symbol whose value is a node of the same model but no
/// further hop of it: the function view of the node is the node itself.
const SAME_HOP: &str = "function";

/// The fields of the model that the expressions read. Found once, when the
/// check is compiled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    /// What is read at each hop from the node itself: level 0 is the node, level
    /// 1 the nodes it relates to, level 2 theirs. A key an expression computes
    /// may be any field of the level it is read at.
    levels: Vec<Level>,
    /// What is read of a value whose hop is not known (what a variable holds):
    /// asked for at every level.
    unknown: Level,
    /// What is read of `request.module`: asked for the module value, never
    /// of the nodes the check selects.
    module: Level,
    /// Whether some expression reads `request.file`.
    request_file: bool,
    /// Whether some expression reads `request.module`.
    request_module: bool,
    /// Whether `request.file.directives` is explicitly read (only available when
    /// judging directive subjects after suppression).
    file_directives: bool,
    /// The names bound where the walk is, innermost last, with what each holds.
    bound: Vec<(String, Bound)>,
    /// Where the values the expressions read come from: which fields are
    /// attributes, and what comprehensions bind to data.
    origins: Origins,
    /// The natives observed in some languages only, by field: the one source
    /// of what a language offers, the environment's.
    restricted: Vec<(String, Languages)>,
    /// The fields whose value is a node, or the nodes, of a symbol: reading a
    /// field of one is a hop away from the node it is read of.
    relations: BTreeSet<String>,
}

/// What a bound name holds, as far as a key made of it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Bound {
    /// A position in a list, which names no field.
    Position,
    /// A list of positions (what `sortBy` binds its input to): a
    /// comprehension over it runs over positions.
    Positions,
    Other,
}

impl Needs {
    /// Needs that read nothing, for the natives of `cel`: which of them a
    /// language lacks, and which are the relations to other nodes.
    #[must_use]
    pub(crate) fn natives(cel: &Env) -> Self {
        Self {
            restricted: cel
                .natives()
                .iter()
                .filter(|native| matches!(native.languages, Languages::Only(_)))
                .map(|native| (native.field.clone(), native.languages.clone()))
                .collect(),
            relations: cel
                .natives()
                .iter()
                .flat_map(|native| native.relations(SubjectKind::Symbol))
                .filter(|field| *field != SAME_HOP)
                .map(str::to_owned)
                .collect(),
            ..Self::default()
        }
    }

    /// Whether the subjects of `language` have the native `field`: every
    /// native that is no restricted one is offered.
    pub(crate) fn offered(&self, field: &str, language: &str) -> bool {
        self.restricted
            .iter()
            .filter(|(name, _)| name == field)
            .all(|(_, languages)| languages.includes(language))
    }

    /// What `expressions` read, and the holes of `templates`. A source that
    /// does not compile asks for nothing: compiling it is an error elsewhere.
    pub(crate) fn of<'a>(
        cel: &Env,
        expressions: impl IntoIterator<Item = &'a str>,
        templates: impl IntoIterator<Item = &'a str>,
    ) -> Self {
        let holes = templates
            .into_iter()
            .filter_map(|text| lighthouse_spec::parse_template(text).ok())
            .flatten()
            .filter_map(|part| match part {
                TemplatePart::Hole(source) => Some(source),
                TemplatePart::Text(_) => None,
            });
        let programs: Vec<Arc<SharedProgram>> = expressions
            .into_iter()
            .map(str::to_owned)
            .chain(holes)
            .filter_map(|source| cel.compile_shared(&source).ok())
            .collect();
        Self::natives(cel).reading_attributed(programs.iter().map(|p| &***p), BTreeSet::new())
    }

    /// What the compiled `programs` read, when `attributes` are the fields of
    /// the attributes they read.
    #[must_use]
    pub(crate) fn reading_attributed<'a>(
        self,
        programs: impl IntoIterator<Item = &'a Program>,
        attributes: BTreeSet<String>,
    ) -> Self {
        let mut needs = Self {
            origins: Origins::new(attributes),
            ..self
        };
        for program in programs {
            needs.read(program);
        }
        needs.settle()
    }

    /// These needs with what was read of values whose hop is not known added
    /// to every level, the first related one at least: the value may be the
    /// node itself or any node related to it.
    fn settle(mut self) -> Self {
        // A level that reads a relation has the level of the nodes it reaches.
        let reached = self
            .levels
            .iter()
            .rposition(|level| {
                level
                    .fields
                    .iter()
                    .any(|f| self.relations.contains(f.as_str()))
            })
            .map_or(0, |last| last + 2);
        let depth = self
            .levels
            .len()
            .max(reached)
            .max(usize::from(self.unknown != Level::default()) + 1);
        self.levels.resize(depth, Level::default());
        for level in &mut self.levels {
            level.merge(&self.unknown);
        }
        self
    }

    /// What an attribute is built with: the fields these needs and `other` ask for.
    pub(crate) fn reading_fields(reads: &Reads) -> Self {
        let node = Level {
            fields: reads.fields.clone(),
            dynamic: reads.dynamic,
            attributes: BTreeSet::new(),
        };
        Self {
            levels: std::iter::once(node)
                .chain(reads.related.iter().cloned())
                .collect(),
            ..Self::default()
        }
    }

    /// The fields of values these needs read.
    pub(crate) fn reads(&self) -> Reads {
        let node = self.levels.first().cloned().unwrap_or_default();
        Reads {
            fields: node.fields,
            dynamic: node.dynamic,
            related: self.levels.iter().skip(1).cloned().collect(),
        }
    }

    /// How many hops from the node these needs read: 0 when only the node is.
    pub(crate) fn hops(&self) -> usize {
        self.levels.len().saturating_sub(1)
    }

    /// Whether some expression reads the field `name` of a value (`n.callers`,
    /// `n.?callers`, `n['callers']`): the way a field of the model is asked
    /// for, so that it is built only for the expressions that use it.
    pub(crate) fn field(&self, name: &str) -> bool {
        self.levels
            .first()
            .is_some_and(|node| node.dynamic || node.fields.contains(name))
    }

    /// The fields of the node that attributes derive, which are read.
    pub(crate) fn attributes(&self) -> BTreeSet<String> {
        self.levels
            .first()
            .map(|node| node.attributes.clone())
            .unwrap_or_default()
    }

    /// Whether some expression reads `request.file`.
    pub(crate) fn request_file(&self) -> bool {
        self.request_file
    }

    /// Whether some expression reads `request.module`.
    pub(crate) fn request_module(&self) -> bool {
        self.request_module
    }

    /// Whether some expression reads the field `name` of `request.module`.
    pub(crate) fn module_field(&self, name: &str) -> bool {
        self.module.dynamic || self.module.fields.contains(name)
    }

    /// Whether the source explicitly reads `request.file.directives`.
    pub(crate) fn reads_file_directives(&self) -> bool {
        self.file_directives
    }

    /// What a node `hop` hops from the node of the check needs: what is read of
    /// the nodes at that distance, and none of the others, so a related node is
    /// not built with what only the node is asked for.
    pub(crate) fn at(&self, hop: usize) -> Self {
        Self {
            levels: vec![self.levels.get(hop).cloned().unwrap_or_default()],
            request_file: false,
            file_directives: self.file_directives,
            origins: self.origins.unbound(),
            restricted: self.restricted.clone(),
            relations: self.relations.clone(),
            ..Self::default()
        }
    }

    fn read(&mut self, program: &Program) {
        self.walk(program.expression());
    }

    fn walk(&mut self, expr: &IdedExpr) {
        match &expr.expr {
            Expr::Select(select) => {
                self.read_field(&select.field, &select.operand);
                self.walk(&select.operand);
            }
            Expr::Call(call) => {
                let operands = call.target.iter().map(|t| &**t).chain(&call.args);
                match call.func_name.as_str() {
                    OPT_SELECT | INDEX | OPT_INDEX => self.keyed(operands),
                    _ => {
                        if let Some((node, field)) = self.origins.member(call) {
                            self.read_field(field, node);
                        }
                        operands.for_each(|operand| self.walk(operand));
                    }
                }
            }
            Expr::Comprehension(comprehension) => self.walk_comprehension(comprehension),
            _ => lighthouse_spec::children(expr)
                .into_iter()
                .for_each(|child| self.walk(child)),
        }
    }

    fn walk_comprehension(&mut self, comprehension: &ComprehensionExpr) {
        let over_positions = self.is_range(&comprehension.iter_range);
        // `cel.bind(name, init, ..)` is a comprehension over no element.
        let binds = lighthouse_spec::is_empty_list(&comprehension.iter_range);
        let init = match &comprehension.accu_init {
            init if binds && self.is_position(init) => Bound::Position,
            init if binds && self.is_range(init) => Bound::Positions,
            _ => Bound::Other,
        };
        let (outside, inside) = Origins::scopes(comprehension);
        outside.into_iter().for_each(|e| self.walk(e));
        let depth = self.bound.len();
        let element = if over_positions {
            Bound::Position
        } else {
            Bound::Other
        };
        self.bound.push((comprehension.iter_var.clone(), element));
        self.bound.push((comprehension.accu_var.clone(), init));
        let mark = self.origins.enter(comprehension);
        inside.into_iter().for_each(|e| self.walk(e));
        self.origins.leave(mark);
        self.bound.truncate(depth);
    }

    /// The field `name` of `operand` is read. What `variables` and `request`
    /// hold by name is no field of the model: `request.file` is the file the
    /// check reads, and what is read of it, of a variable or of the params is
    /// asked for as of any other value.
    fn read_field(&mut self, name: &str, operand: &IdedExpr) {
        match self.origins.origin(operand) {
            Origin::Variables | Origin::Attribute => {}
            Origin::Request => {
                self.request_file |= name == "file";
                self.request_module |= name == "module";
            }
            Origin::Node if self.origins.has(name) => {
                if let Some(hop) = self.hop(operand).filter(|hop| *hop > 0) {
                    self.level(hop).attributes.insert(name.to_owned());
                }
            }
            Origin::Params | Origin::Node => self.insert(name, operand),
        }
    }

    /// The field `name` of the model, read from `operand`.
    fn insert(&mut self, name: &str, operand: &IdedExpr) {
        if self
            .origins
            .path(operand)
            .is_some_and(|path| path.anchor == Anchor::RequestModule && path.via.is_empty())
        {
            self.module.fields.insert(name.to_owned());
            return;
        }
        match self.hop(operand) {
            Some(hop) => {
                self.level(hop).fields.insert(name.to_owned());
            }
            None => {
                self.unknown.fields.insert(name.to_owned());
            }
        }
        // The file value can be passed through a CEL variable or function
        // parameter. No other model value has this field.
        if name == "directives" && !rooted_in(operand, PARAMS) {
            self.file_directives = true;
        }
    }

    /// The hops from the node of the check the value `operand` is, when they
    /// are known: the relations its path goes through.
    fn hop(&self, operand: &IdedExpr) -> Option<usize> {
        let path = self.origins.path(operand)?;
        Some(
            path.via
                .iter()
                .filter(|field| self.relations.contains(field.as_str()))
                .count(),
        )
    }

    /// What is read of the nodes `hop` hops away.
    fn level(&mut self, hop: usize) -> &mut Level {
        if self.levels.len() <= hop {
            self.levels.resize(hop + 1, Level::default());
        }
        &mut self.levels[hop]
    }

    /// A selection or an index: `operand.?key`, `operand['key']` or
    /// `operand[expr]`. A string key is a field; a key that is computed may be
    /// any field, unless the operand is the params.
    fn keyed<'a>(&mut self, operands: impl Iterator<Item = &'a IdedExpr>) {
        let operands: Vec<&IdedExpr> = operands.collect();
        let [operand, key] = operands.as_slice() else {
            operands.into_iter().for_each(|o| self.walk(o));
            return;
        };
        match &key.expr {
            Expr::Literal(LiteralValue::String(name)) => self.read_field(name, operand),
            Expr::Literal(_) => {}
            _ if self.is_position(key) => self.walk(key),
            _ => {
                let origin = self.origins.origin(operand);
                self.request_file |= origin == Origin::Request;
                self.request_module |= origin == Origin::Request;
                if origin == Origin::Node {
                    match self.hop(operand) {
                        Some(hop) => self.level(hop).dynamic = true,
                        None => self.unknown.dynamic = true,
                    }
                }
                self.walk(key);
            }
        }
        self.walk(operand);
    }

    /// Whether the key is a position in a list, by its syntax: a number names
    /// no field. So are `size(l)`, `int(x)` and `l.indexOf(x)`, a difference
    /// or a product (no string is made by one), a sum with a number, a choice
    /// between positions, and a variable bound to one or running over
    /// `lists.range`.
    fn is_position(&self, key: &IdedExpr) -> bool {
        match &key.expr {
            Expr::Literal(LiteralValue::Int(_) | LiteralValue::UInt(_)) => true,
            Expr::Ident(name) => self.holds(name) == Some(Bound::Position),
            Expr::Call(call) => match call.func_name.as_str() {
                "size" | "int" | "indexOf" | "_-_" | "_*_" | "_/_" | "_%_" => true,
                "_+_" => call.args.iter().any(|a| self.is_position(a)),
                "_?_:_" => call.args.iter().skip(1).all(|a| self.is_position(a)),
                _ => false,
            },
            _ => false,
        }
    }

    /// What the name holds that is bound last by `name`.
    fn holds(&self, name: &str) -> Option<Bound> {
        let found = self.bound.iter().rev().find(|(bound, _)| bound == name);
        found.map(|(_, holds)| *holds)
    }
}

impl Needs {
    /// Whether the expression is `lists.range(n)`, a `filter` of numbers like
    /// it, a variable bound to one, or the `sortBy` of one: a list of
    /// positions.
    fn is_range(&self, expr: &IdedExpr) -> bool {
        match &expr.expr {
            Expr::Ident(name) => self.holds(name) == Some(Bound::Positions),
            Expr::Call(call) => {
                call.func_name == "lists.range"
                    || call.func_name == "misplaced"
                    || (call.func_name == "range"
                        && matches!(call.target.as_deref().map(|t| &t.expr), Some(Expr::Ident(n)) if n == "lists"))
            }
            Expr::Comprehension(c) if lighthouse_spec::is_empty_list(&c.iter_range) => {
                // `list.sortBy(e, key)` is `cel.bind(input, list, input.@sortByAssociatedKeys(..))`.
                self.is_range(&c.accu_init)
                    && matches!(&c.result.expr, Expr::Call(call)
                        if call.func_name.ends_with("sortByAssociatedKeys"))
            }
            Expr::Comprehension(c) => {
                self.is_range(&c.iter_range) && keeps_variable(&c.loop_step, &c.iter_var)
            }
            _ => false,
        }
    }
}

/// Whether the step of a comprehension appends the iteration variable itself
/// (a `filter`), as opposed to something computed from it (a `map`).
/// The string `program` compares `root.field` to in its leading conjunct: the
/// program is `root.field == '<value>'`, or a chain of `&&` that starts with it.
/// Nothing else is read: a `||`, a negation, a conjunct that is not the first
/// or a value that is not a literal says nothing of which subjects pass.
pub(crate) fn leading_equality(program: &Program, root: &str, field: &str) -> Option<String> {
    let mut at = program.expression();
    loop {
        let Expr::Call(call) = &at.expr else {
            return None;
        };
        match (call.func_name.as_str(), call.args.as_slice()) {
            ("_&&_", [first, _]) => at = first,
            ("_==_", [left, right]) => {
                let Expr::Select(select) = &left.expr else {
                    return None;
                };
                let names_it = select.field == field
                    && matches!(&select.operand.expr, Expr::Ident(name) if name == root);
                return match &right.expr {
                    Expr::Literal(LiteralValue::String(value)) if names_it => {
                        Some(value.to_string())
                    }
                    _ => None,
                };
            }
            _ => return None,
        }
    }
}

fn keeps_variable(step: &IdedExpr, variable: &str) -> bool {
    match &step.expr {
        Expr::List(list) => {
            matches!(list.elements.as_slice(), [e] if matches!(&e.expr, Expr::Ident(n) if n == variable))
        }
        _ => lighthouse_spec::children(step)
            .into_iter()
            .any(|child| keeps_variable(child, variable)),
    }
}

#[cfg(test)]
mod tests;
