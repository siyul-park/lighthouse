//! The CEL expressions and `{{ cel }}` templates a rule's check and fix
//! carry: split once, and described when they do not hold.

use std::collections::BTreeSet;

use cel::common::ast::{EntryExpr, Expr, IdedEntryExpr, IdedExpr, LiteralValue};

use crate::{Env, Origin, Origins, is_root, origin::is_keyed, rooted_in};

/// The value a check judges: the selected subject, whatever its kind.
pub const OBJECT: &str = "object";
/// The resolved parameters of the rule.
pub const PARAMS: &str = "params";
/// The named intermediate values of the check: `variables.<name>`.
pub const VARIABLES: &str = "variables";
/// The context of the run: the `file`, the `rule`, the `finding` of a fix
/// and the `language`.
pub const REQUEST: &str = "request";

/// The names every expression of a check reads its input from; no variable or
/// parameter of a check may be called by one.
pub(crate) const ROOTS: [&str; 4] = [OBJECT, PARAMS, VARIABLES, REQUEST];

/// What `request` has: the file of the run, the rule, the finding of a
/// fix and the language.
pub const REQUEST_FIELDS: [&str; 5] = ["file", "module", "rule", "finding", "language"];

/// What a program reads of one of the roots: the fields it names and whether
/// it also reads the root as a whole or by a computed key.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RootReads {
    pub fields: BTreeSet<String>,
    pub whole: bool,
}

/// One part of a `{{ cel }}` template: literal text, or the source of a hole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TemplatePart {
    Text(String),
    Hole(String),
}

/// A function a program calls.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Call {
    pub name: String,
    /// The namespace of the function (`regex` of `regex.extract(..)`), if it has one.
    pub namespace: Option<String>,
    /// Whether it is called on a value (`list.size()`), not as `size(list)`.
    pub member: bool,
    /// The statically known type of a literal receiver, when present.
    pub receiver_type: Option<String>,
    /// The arguments it is given, not counting the value of a member call.
    pub args: usize,
}

/// A field `field` read of a node: `object.f`, `request.file.f`, `n.f`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct FieldRead {
    pub anchor: Anchor,
    /// The fields read from the anchor, one after the other, to reach the
    /// value `field` is read of (`object.callers.exists(c, c.name)` reads
    /// `name` through `callers`): empty for the anchor itself and for a value
    /// whose origin is not known.
    pub via: Vec<String>,
    pub field: String,
}

/// The walk of `field_reads`: where the values are from, and what the names a
/// comprehension binds stand for.
struct Reading {
    origins: Origins,
}

impl Reading {
    fn walk(&mut self, expr: &IdedExpr, into: &mut BTreeSet<FieldRead>) {
        match &expr.expr {
            Expr::Select(select) => {
                into.extend(self.read(&select.operand, &select.field));
            }
            Expr::Call(call) if is_keyed(&call.func_name) => {
                if let [operand, key] = operands(call).as_slice()
                    && let Expr::Literal(LiteralValue::String(field)) = &key.expr
                {
                    into.extend(self.read(operand, field.inner()));
                }
            }
            Expr::Call(call) => {
                if let Some((node, field)) = self.origins.member(call) {
                    into.extend(self.read(node, field));
                }
            }
            _ => {}
        }
        if let Expr::Comprehension(c) = &expr.expr {
            let (outside, inside) = Origins::scopes(c);
            outside.into_iter().for_each(|e| self.walk(e, into));
            let mark = self.origins.enter(c);
            inside.into_iter().for_each(|e| self.walk(e, into));
            self.origins.leave(mark);
        } else {
            children(expr)
                .into_iter()
                .for_each(|child| self.walk(child, into));
        }
    }

    /// What `field` read of `operand` is a read of, when it is of a node.
    fn read(&self, operand: &IdedExpr, field: &str) -> Option<FieldRead> {
        if self.origins.origin(operand) != Origin::Node
            || rooted_in(operand, VARIABLES)
            || (rooted_in(operand, REQUEST) && !beneath_request_node(operand))
        {
            return None;
        }
        let path = self.origins.path(operand);
        Some(FieldRead {
            anchor: path.as_ref().map_or(Anchor::Other, |path| path.anchor),
            via: path.map(|path| path.via).unwrap_or_default(),
            field: field.to_owned(),
        })
    }
}

/// What a read value is rooted in, for a field read of a node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Anchor {
    /// The `object` itself.
    Object,
    /// The file of the run, `request.file`.
    RequestFile,
    /// The module of the subject, `request.module`.
    RequestModule,
    /// Any other value of the model: an element of a list, a bound name.
    Other,
}

/// The expressions directly inside `expr`: the operands of a call or a
/// selection, the parts of a comprehension, the elements and the entries of a
/// literal.
pub fn children(expr: &IdedExpr) -> Vec<&IdedExpr> {
    match &expr.expr {
        Expr::Select(select) => vec![&select.operand],
        Expr::Call(call) => call.target.iter().map(|t| &**t).chain(&call.args).collect(),
        Expr::Comprehension(c) => vec![
            &c.iter_range,
            &c.accu_init,
            &c.loop_cond,
            &c.loop_step,
            &c.result,
        ],
        Expr::List(list) => list.elements.iter().collect(),
        Expr::Map(map) => entries(&map.entries),
        Expr::Struct(structure) => entries(&structure.entries),
        Expr::Ident(_) | Expr::Literal(_) | Expr::Unspecified => Vec::new(),
    }
}

/// Whether the expression is the list `[]`.
pub fn is_empty_list(expr: &IdedExpr) -> bool {
    matches!(&expr.expr, Expr::List(list) if list.elements.is_empty())
}

/// What `program` reads of `root` (`variables`, `request`, ...): `root.field`,
/// `root['field']` and `has(root.field)` name a field; any other use reads the
/// root whole. A name a comprehension binds is not the root.
pub fn root_reads(program: &cel::Program, root: &str) -> RootReads {
    fn field_of(operands: &[&IdedExpr], root: &str, bound: &[String]) -> Option<Option<String>> {
        let [operand, key] = operands else {
            return None;
        };
        let Expr::Ident(name) = &operand.expr else {
            return None;
        };
        if name != root || bound.contains(name) {
            return None;
        }
        match &key.expr {
            Expr::Literal(LiteralValue::String(field)) => Some(Some(field.inner().to_owned())),
            _ => Some(None),
        }
    }
    fn walk(expr: &IdedExpr, root: &str, bound: &mut Vec<String>, reads: &mut RootReads) {
        match &expr.expr {
            Expr::Ident(name) => {
                if name == root && !bound.contains(name) {
                    reads.whole = true;
                }
            }
            Expr::Select(select) => {
                if let Expr::Ident(name) = &select.operand.expr
                    && name == root
                    && !bound.contains(name)
                {
                    reads.fields.insert(select.field.clone());
                } else {
                    walk(&select.operand, root, bound, reads);
                }
            }
            Expr::Call(call) => {
                let operands: Vec<&IdedExpr> =
                    call.target.iter().map(|t| &**t).chain(&call.args).collect();
                let keyed = is_keyed(&call.func_name);
                match keyed.then(|| field_of(&operands, root, bound)).flatten() {
                    Some(Some(field)) => {
                        reads.fields.insert(field);
                    }
                    Some(None) => {
                        reads.whole = true;
                        walk(operands[1], root, bound, reads);
                    }
                    None => operands
                        .into_iter()
                        .for_each(|o| walk(o, root, bound, reads)),
                }
            }
            Expr::Comprehension(c) => {
                walk(&c.iter_range, root, bound, reads);
                walk(&c.accu_init, root, bound, reads);
                let before = bound.len();
                bound.push(c.iter_var.clone());
                bound.extend(c.iter_var2.clone());
                bound.push(c.accu_var.clone());
                walk(&c.loop_cond, root, bound, reads);
                walk(&c.loop_step, root, bound, reads);
                walk(&c.result, root, bound, reads);
                bound.truncate(before);
            }
            _ => children(expr)
                .into_iter()
                .for_each(|c| walk(c, root, bound, reads)),
        }
    }
    let mut reads = RootReads::default();
    walk(program.expression(), root, &mut Vec::new(), &mut reads);
    reads
}

/// The names of the variables a program reads: every `variables.<name>`.
pub fn variable_reads(program: &cel::Program) -> BTreeSet<String> {
    root_reads(program, VARIABLES).fields
}

/// The identifiers a program names: its variables, the variables its
/// comprehensions bind, and the functions it calls.
pub fn program_identifiers(program: &cel::Program) -> BTreeSet<String> {
    fn collect(expr: &IdedExpr, into: &mut BTreeSet<String>) {
        match &expr.expr {
            Expr::Ident(name) => {
                into.insert(name.clone());
            }
            Expr::Call(call) => {
                into.insert(call.func_name.clone());
            }
            _ => {}
        }
        children(expr).into_iter().for_each(|c| collect(c, into));
    }
    let mut names = BTreeSet::new();
    collect(program.expression(), &mut names);
    names
}

/// The functions a program calls, each once.
pub fn program_calls(cel: &Env, program: &cel::Program) -> BTreeSet<Call> {
    fn collect(cel: &Env, expr: &IdedExpr, into: &mut BTreeSet<Call>) {
        if let Expr::Call(call) = &expr.expr {
            let namespace = call
                .target
                .as_deref()
                .and_then(|target| match &target.expr {
                    Expr::Ident(name) if cel.is_namespace(name) => Some(name.clone()),
                    _ => None,
                });
            into.insert(Call {
                name: call.func_name.clone(),
                member: call.target.is_some() && namespace.is_none(),
                receiver_type: call
                    .target
                    .as_deref()
                    .and_then(receiver_type)
                    .map(str::to_owned),
                namespace,
                args: call.args.len(),
            });
        }
        children(expr)
            .into_iter()
            .for_each(|c| collect(cel, c, into));
    }
    let mut calls = BTreeSet::new();
    collect(cel, program.expression(), &mut calls);
    calls
}

/// The variables a program reads from its scope: the identifiers it names that
/// no comprehension binds and that are no namespace of a function.
pub fn free_variables(cel: &Env, program: &cel::Program) -> BTreeSet<String> {
    fn collect(cel: &Env, expr: &IdedExpr, bound: &mut Vec<String>, into: &mut BTreeSet<String>) {
        match &expr.expr {
            Expr::Ident(name) => {
                if !bound.contains(name) && !cel.is_namespace(name) {
                    into.insert(name.clone());
                }
            }
            Expr::Comprehension(c) => {
                // The range and the initial value are read outside the variables
                // the comprehension binds.
                collect(cel, &c.iter_range, bound, into);
                collect(cel, &c.accu_init, bound, into);
                let before = bound.len();
                bound.push(c.iter_var.clone());
                bound.extend(c.iter_var2.clone());
                bound.push(c.accu_var.clone());
                collect(cel, &c.loop_cond, bound, into);
                collect(cel, &c.loop_step, bound, into);
                collect(cel, &c.result, bound, into);
                bound.truncate(before);
            }
            _ => children(expr)
                .into_iter()
                .for_each(|c| collect(cel, c, bound, into)),
        }
    }
    let mut names = BTreeSet::new();
    collect(cel, program.expression(), &mut Vec::new(), &mut names);
    names
}

/// The names an expression uses: its identifiers, the functions it calls and
/// the variables it reads; a source that does not compile names none.
pub fn identifiers(cel: &Env, source: &str) -> BTreeSet<String> {
    cel.compile_shared(source).map_or_else(
        |_| BTreeSet::new(),
        |p| {
            let mut names = program_identifiers(&p);
            names.extend(variable_reads(&p));
            names
        },
    )
}

/// The fields `program` reads by name of values of the model: not of the
/// `params`, the `variables`, the other fields of `request` or the value of an
/// attribute (its fields are among `attributes`), which are data.
pub fn field_reads(program: &cel::Program, attributes: &BTreeSet<String>) -> BTreeSet<FieldRead> {
    let mut reads = BTreeSet::new();
    Reading {
        origins: Origins::new(attributes.clone()),
    }
    .walk(program.expression(), &mut reads);
    reads
}

/// Splits a template into its text and its `{{ cel }}` holes; the one parser
/// every template of a rule (check messages, fix names and texts) goes
/// through. It does not compile the holes.
pub fn parse_template(text: &str) -> Result<Vec<TemplatePart>, String> {
    let mut parts = Vec::new();
    let mut rest = text;
    while let Some(open) = rest.find("{{") {
        let (before, after) = rest.split_at(open);
        if !before.is_empty() {
            parts.push(TemplatePart::Text(before.to_owned()));
        }
        let Some(close) = after.find("}}") else {
            return Err("`{{` is never closed".to_owned());
        };
        parts.push(TemplatePart::Hole(after[2..close].trim().to_owned()));
        rest = &after[close + 2..];
    }
    if !rest.is_empty() {
        parts.push(TemplatePart::Text(rest.to_owned()));
    }
    Ok(parts)
}

/// Why `source`, written as `what`, is not a CEL expression.
pub(crate) fn compile_problem(cel: &Env, what: &str, source: &str) -> Option<String> {
    let program = match cel.compile_shared(source) {
        Ok(program) => program,
        Err(e) => return Some(format!("{what}: {e}")),
    };
    program_calls(cel, &program)
        .iter()
        .any(|call| call.name == "matches" && call.namespace.is_none())
        .then(|| {
            format!(
                "{what}: `matches` is not a function of rules, use `regex.matches(text, pattern)`"
            )
        })
}

/// Why the `{{ cel }}` template `text`, written as `what`, is not well formed.
pub(crate) fn template_problem(cel: &Env, what: &str, text: &str) -> Option<String> {
    match parse_template(text) {
        Err(problem) => Some(format!("{what}: {problem}")),
        Ok(parts) => parts.iter().find_map(|part| match part {
            TemplatePart::Hole(source) => {
                compile_problem(cel, &format!("{what}: `{source}`"), source)
            }
            TemplatePart::Text(_) => None,
        }),
    }
}

/// Whether `expr` is `request.file` or `request.module`, or read beneath
/// one: the only parts of the `request` that are nodes of the model.
fn beneath_request_node(expr: &IdedExpr) -> bool {
    match &expr.expr {
        Expr::Select(select) => {
            (matches!(select.field.as_str(), "file" | "module")
                && is_root(&select.operand, REQUEST))
                || beneath_request_node(&select.operand)
        }
        Expr::Call(call) if is_keyed(&call.func_name) => {
            call.args.first().is_some_and(beneath_request_node)
                || call.target.as_deref().is_some_and(beneath_request_node)
        }
        _ => false,
    }
}

fn operands(call: &cel::common::ast::CallExpr) -> Vec<&IdedExpr> {
    call.target.iter().map(|t| &**t).chain(&call.args).collect()
}

fn entries(entries: &[IdedEntryExpr]) -> Vec<&IdedExpr> {
    entries
        .iter()
        .flat_map(|entry| match &entry.expr {
            EntryExpr::StructField(field) => vec![&field.value],
            EntryExpr::MapEntry(entry) => vec![&entry.key, &entry.value],
        })
        .collect()
}

fn receiver_type(expr: &IdedExpr) -> Option<&'static str> {
    match &expr.expr {
        Expr::Literal(LiteralValue::Boolean(_)) => Some("bool"),
        Expr::Literal(LiteralValue::Bytes(_)) => Some("bytes"),
        Expr::Literal(LiteralValue::Double(_)) => Some("double"),
        Expr::Literal(LiteralValue::Int(_) | LiteralValue::UInt(_)) => Some("int"),
        Expr::Literal(LiteralValue::Null) => Some("null_type"),
        Expr::Literal(LiteralValue::String(_)) => Some("string"),
        Expr::List(_) => Some("list"),
        Expr::Map(_) => Some("map"),
        Expr::Struct(_) => Some("object"),
        _ => None,
    }
}
