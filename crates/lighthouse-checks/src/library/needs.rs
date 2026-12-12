//! What the expressions of a check ask for, found from their syntax trees.

use std::collections::BTreeSet;

use cel::{
    Program,
    common::ast::{
        Expr, IdedExpr, LiteralValue,
        operators::{INDEX, OPT_INDEX, OPT_SELECT},
    },
};
use lighthouse_plugin::Reads;
use lighthouse_spec::{Env, TemplatePart};

use lighthouse_spec::{OBJECT, PARAMS, REQUEST, VARIABLES};

/// The fields of the model that the expressions read. Found once, when the
/// check is compiled.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Needs {
    fields: BTreeSet<String>,
    /// The fields read from something other than the node itself: what a
    /// related node needs of its own.
    related: BTreeSet<String>,
    /// Some expression indexes a value by a key it computes, so any field may
    /// be read.
    dynamic: bool,
    /// Some key computed for a value other than the node itself.
    related_dynamic: bool,
    /// Whether some expression reads `request.file`.
    request_file: bool,
    /// Whether `request.file.directives` is explicitly read (only available when
    /// judging directive subjects after suppression).
    file_directives: bool,
    /// The variables of the comprehensions being walked that run over
    /// `lists.range`: they hold positions in a list, never a field name.
    positions: Vec<String>,
    /// The variables bound, being walked, to a list of positions (what
    /// `sortBy` binds its input to): a comprehension over one runs over
    /// positions too.
    ranges: Vec<String>,
    /// The fields of the attributes the expressions read: a value read of a node
    /// by one of them is derived, not a field of the model, and what is read
    /// beneath it is data.
    attributes: BTreeSet<String>,
    /// The variables being walked that are bound to a value of an attribute, or
    /// to the elements of one: what they read is data too.
    derived: Vec<String>,
}

impl Needs {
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
        let programs: Vec<Program> = expressions
            .into_iter()
            .map(str::to_owned)
            .chain(holes)
            .filter_map(|source| cel.compile(&source).ok())
            .collect();
        Self::reading(&programs)
    }

    /// What the compiled `programs` read.
    pub(crate) fn reading<'a>(programs: impl IntoIterator<Item = &'a Program>) -> Self {
        Self::reading_attributed(programs, BTreeSet::new())
    }

    /// What the compiled `programs` read, when `attributes` are the fields of
    /// the attributes they read.
    pub(crate) fn reading_attributed<'a>(
        programs: impl IntoIterator<Item = &'a Program>,
        attributes: BTreeSet<String>,
    ) -> Self {
        let mut needs = Self {
            attributes,
            ..Self::default()
        };
        for program in programs {
            needs.read(program);
        }
        needs
    }

    /// What a fact is built with: the fields these needs and `other` ask for.
    pub(crate) fn reading_fields(reads: &Reads) -> Self {
        Self {
            fields: reads.fields.clone(),
            related: reads.related.clone(),
            dynamic: reads.dynamic,
            related_dynamic: reads.related_dynamic,
            ..Self::default()
        }
    }

    /// The fields of values these needs read.
    pub(crate) fn reads(&self) -> Reads {
        Reads {
            fields: self.fields.clone(),
            related: self.related.clone(),
            dynamic: self.dynamic,
            related_dynamic: self.related_dynamic,
        }
    }

    /// Whether some expression reads the field `name` of a value (`n.callers`,
    /// `n.?callers`, `n['callers']`): the way a field of the model is asked
    /// for, so that it is built only for the expressions that use it.
    pub(crate) fn field(&self, name: &str) -> bool {
        self.dynamic || self.fields.contains(name)
    }

    /// Whether some expression reads `request.file`.
    pub(crate) fn request_file(&self) -> bool {
        self.request_file
    }

    /// Whether the source explicitly reads `request.file.directives`.
    pub(crate) fn reads_file_directives(&self) -> bool {
        self.file_directives
    }

    /// What a node related to another one needs: the fields read from
    /// anything but the subject of the check, and none of the others, so a
    /// related node is not built with what only the subject is asked for.
    pub(crate) fn of_related(&self) -> Self {
        Self {
            fields: self.related.clone(),
            related: self.related.clone(),
            dynamic: self.related_dynamic,
            related_dynamic: self.related_dynamic,
            request_file: false,
            file_directives: self.file_directives,
            positions: Vec::new(),
            ranges: Vec::new(),
            attributes: BTreeSet::new(),
            derived: Vec::new(),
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
                    _ => operands.for_each(|operand| self.walk(operand)),
                }
            }
            Expr::Comprehension(comprehension) => {
                let positional = self.is_range(&comprehension.iter_range);
                let binds_range = lighthouse_spec::is_empty_list(&comprehension.iter_range)
                    && self.is_range(&comprehension.accu_init);
                if positional {
                    self.positions.push(comprehension.iter_var.clone());
                }
                if binds_range {
                    self.ranges.push(comprehension.accu_var.clone());
                }
                // A variable that runs over, or is bound to, a value of an
                // attribute holds data.
                let mut bound = Vec::new();
                if self.origin(&comprehension.iter_range) == Origin::Attribute {
                    bound.push(comprehension.iter_var.clone());
                    bound.extend(comprehension.iter_var2.clone());
                }
                if lighthouse_spec::is_empty_list(&comprehension.iter_range)
                    && self.origin(&comprehension.accu_init) == Origin::Attribute
                {
                    bound.push(comprehension.accu_var.clone());
                }
                let before = self.derived.len();
                self.derived.extend(bound);
                lighthouse_spec::children(expr)
                    .into_iter()
                    .for_each(|child| self.walk(child));
                self.derived.truncate(before);
                if positional {
                    self.positions.pop();
                }
                if binds_range {
                    self.ranges.pop();
                }
            }
            _ => lighthouse_spec::children(expr)
                .into_iter()
                .for_each(|child| self.walk(child)),
        }
    }

    /// The field `name` of `operand` is read. What `variables` and `request`
    /// hold by name is no field of the model: `request.file` is the file the
    /// check reads, and what is read of it, of a variable or of the params is
    /// asked for as of any other value.
    fn read_field(&mut self, name: &str, operand: &IdedExpr) {
        match self.origin(operand) {
            Origin::Variables | Origin::Attribute => {}
            Origin::Request => self.request_file |= name == "file",
            Origin::Node if self.attributes.contains(name) => {}
            Origin::Params | Origin::Node => self.insert(name, operand),
        }
    }

    /// Where the value `expr` comes from.
    fn origin(&self, expr: &IdedExpr) -> Origin {
        if rooted_in_params(expr) {
            Origin::Params
        } else if is_root(expr, VARIABLES) {
            Origin::Variables
        } else if is_root(expr, REQUEST) {
            Origin::Request
        } else if self.is_attribute(expr)
            || matches!(&expr.expr, Expr::Ident(name) if self.derived.contains(name))
        {
            Origin::Attribute
        } else {
            Origin::Node
        }
    }

    /// Whether `expr` is the value of an attribute of a node, or something
    /// read beneath one.
    fn is_attribute(&self, expr: &IdedExpr) -> bool {
        let (name, operand) = match &expr.expr {
            Expr::Select(select) => (Some(select.field.as_str()), &*select.operand),
            Expr::Call(call)
                if matches!(call.func_name.as_str(), OPT_SELECT | INDEX | OPT_INDEX) =>
            {
                let operands: Vec<&IdedExpr> =
                    call.target.iter().map(|t| &**t).chain(&call.args).collect();
                let [operand, key] = operands.as_slice() else {
                    return false;
                };
                let name = match &key.expr {
                    Expr::Literal(LiteralValue::String(name)) => Some(name.inner()),
                    _ => None,
                };
                (name, *operand)
            }
            _ => return false,
        };
        match self.origin(operand) {
            Origin::Attribute => true,
            Origin::Node => name.is_some_and(|name| self.attributes.contains(name)),
            _ => false,
        }
    }

    /// The field `name` of the model, read from `operand`.
    fn insert(&mut self, name: &str, operand: &IdedExpr) {
        self.fields.insert(name.to_owned());
        // The file value can be passed through a CEL variable or function
        // parameter. No other model value has this field.
        if name == "directives" && !rooted_in_params(operand) {
            self.file_directives = true;
        }
        if !is_subject(operand) {
            self.related.insert(name.to_owned());
        }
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
                let origin = self.origin(operand);
                self.request_file |= origin == Origin::Request;
                let any = origin == Origin::Node;
                self.dynamic |= any;
                self.related_dynamic |= any && !is_subject(operand);
                self.walk(key);
            }
        }
        self.walk(operand);
    }

    /// Whether the key is a position in a list, by its syntax: `size(l) - 1`
    /// names no field, nor does a variable that runs over `lists.range`.
    fn is_position(&self, key: &IdedExpr) -> bool {
        match &key.expr {
            Expr::Literal(LiteralValue::Int(_) | LiteralValue::UInt(_)) => true,
            Expr::Ident(name) => self.positions.contains(name),
            Expr::Call(call) => match call.func_name.as_str() {
                "size" => true,
                "_+_" | "_-_" | "_*_" | "_/_" | "_%_" => {
                    call.args.iter().all(|a| self.is_position(a))
                }
                _ => false,
            },
            _ => false,
        }
    }
}

impl Needs {
    /// Whether the expression is `lists.range(n)`, a `filter` of numbers like
    /// it, a variable bound to one, or the `sortBy` of one: a list of
    /// positions.
    fn is_range(&self, expr: &IdedExpr) -> bool {
        match &expr.expr {
            Expr::Ident(name) => self.ranges.contains(name),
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

/// Where the value an expression reads a field of comes from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    /// The `params` or a field of them: data, never nodes; a dynamic key into
    /// them reads no field.
    Params,
    /// `variables`: its fields are the check's variables.
    Variables,
    /// `request`: its fields are the context of the run.
    Request,
    /// A value derived by an attribute, and what is read beneath it: data, never
    /// a field of the model.
    Attribute,
    /// Anything else: a node of the model.
    Node,
}

/// Whether the step of a comprehension appends the iteration variable itself
/// (a `filter`), as opposed to something computed from it (a `map`).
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

/// Whether the expression is the node the check is about: the `object`, or
/// the file of the run, which is the subject of the file it is read from.
fn is_subject(expr: &IdedExpr) -> bool {
    match &expr.expr {
        Expr::Ident(name) => name == OBJECT,
        Expr::Select(select) => select.field == "file" && is_root(&select.operand, REQUEST),
        _ => false,
    }
}

fn is_root(expr: &IdedExpr, root: &str) -> bool {
    matches!(&expr.expr, Expr::Ident(name) if name == root)
}

/// Whether the expression is the params or a field of them.
fn rooted_in_params(expr: &IdedExpr) -> bool {
    match &expr.expr {
        Expr::Ident(name) => name == PARAMS,
        Expr::Select(select) => rooted_in_params(&select.operand),
        Expr::Call(call) if matches!(call.func_name.as_str(), OPT_SELECT | INDEX | OPT_INDEX) => {
            call.args.first().is_some_and(rooted_in_params)
                || call.target.as_deref().is_some_and(rooted_in_params)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests;
