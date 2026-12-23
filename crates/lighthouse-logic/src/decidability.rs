//! The decidability of a rule: how far it can be reasoned about without running
//! it. `formal`: a cel check the translator reads as a query. `order`: its fix
//! moves or reorders declarations. `undecided`: the rest, with the reason, so
//! that what widening the fragment would buy can be counted.
//!
//! Known limit: a `move` to `before(x)` or `after(x)` is O even when `x` is in
//! another file; only the `start` and `end` anchors, which name a file, are
//! read as placement.

#[cfg(test)]
mod tests;

use cel::{
    Program,
    common::ast::{Expr, IdedExpr, LiteralValue},
};
use lighthouse_spec::{CelCheck, Check, Env, Fix, Rule, children};
use schemars::JsonSchema;
use serde::Serialize;

use crate::translate;

/// The operations of a fix that order declarations.
const ORDERING: [&str; 2] = ["move", "reorder"];

/// The anchors of `move` that name a file, so the declaration may leave its own.
const FILE_ANCHORS: [&str; 2] = ["start", "end"];

/// A decidability and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Classified {
    pub decidability: Decidability,
    /// `translated` for `formal`; `fix:move` or `fix:reorder` for `order`; for
    /// `undecided` one of
    /// `no-check`, `no-select`, `model`, `command`, `abstain`, `no-condition`,
    /// `placement` or `outside-fragment:<construct>`, the construct a stable token
    /// such as `ternary`, `index`, `flatten`, `two-fields`.
    pub decidability_reason: String,
}

/// How far a rule can be reasoned about without running it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Decidability {
    /// A formal check: a union of conjunctive queries with comparisons.
    Formal,
    /// An order check: its fix moves or reorders declarations.
    Order,
    /// A check no formal engine reads: a model, a command, a move across
    /// files, or CEL outside the fragment.
    Undecided,
}

impl Decidability {
    /// The word as output writes it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Formal => "formal",
            Self::Order => "order",
            Self::Undecided => "undecided",
        }
    }
}

/// How a fix orders declarations.
enum Ordering {
    /// Within the file: `move` to a declaration's side, or `reorder`.
    Within(&'static str),
    /// A `move` to the start or end of a file, which may be another.
    Across,
}

/// The decidability of `rule`, read from its document alone.
pub fn decidability(env: &Env, rule: &Rule) -> Classified {
    let mut checks = rule.checks();
    let Some(first) = checks.next() else {
        return classified(Decidability::Undecided, "no-check");
    };
    // The rule is as hard to reason about as its hardest block.
    let mut hardest = block_decidability(env, rule, first);
    for check in checks {
        let other = block_decidability(env, rule, check);
        if other.decidability > hardest.decidability {
            hardest = other;
        }
    }
    hardest
}

fn block_decidability(env: &Env, rule: &Rule, check: &Check) -> Classified {
    let block = check.kind.block();
    // A model does not decide the same way twice, and a command is a program
    // of its own: neither is a CEL check to reason about.
    let cel = match block.as_cel(rule.scope.subject) {
        Some(cel) if block.deterministic() => cel,
        _ => return classified(Decidability::Undecided, block.name()),
    };
    let cel = cel.as_ref();
    let Some(select) = cel.selects(rule.scope.subject) else {
        return classified(Decidability::Undecided, "no-select");
    };
    if cel.abstain.is_some() {
        return classified(Decidability::Undecided, "abstain");
    }
    if never(env, cel) {
        return classified(Decidability::Undecided, "no-condition");
    }
    match orders(env, rule) {
        Some(Ordering::Across) => return classified(Decidability::Undecided, "placement"),
        Some(Ordering::Within(operation)) => {
            return classified(Decidability::Order, format!("fix:{operation}"));
        }
        None => {}
    }
    match translate(env, cel, select) {
        Ok(_) => classified(Decidability::Formal, "translated"),
        Err(reject) => classified(
            Decidability::Undecided,
            format!("outside-fragment:{}", reject.construct()),
        ),
    }
}

fn classified(decidability: Decidability, reason: impl Into<String>) -> Classified {
    Classified {
        decidability,
        decidability_reason: reason.into(),
    }
}

/// Whether the `where` is the literal `false`: the check only asks a model.
fn never(env: &Env, cel: &CelCheck) -> bool {
    env.compile(&cel.condition).is_ok_and(|program| {
        matches!(&program.expression().expr,
            Expr::Literal(LiteralValue::Boolean(b)) if !*b.inner())
    })
}

/// The ordering the fixes' edits call, if they call one: the placement of
/// any block over the ordering of another.
fn orders(env: &Env, rule: &Rule) -> Option<Ordering> {
    rule.fixes()
        .filter_map(|fix| ordering_of(env, fix))
        .max_by_key(|ordering| matches!(ordering, Ordering::Across))
}

/// The ordering the edits of one fix call, if they call one.
fn ordering_of(env: &Env, fix: &Fix) -> Option<Ordering> {
    let sources = fix.kind.block().sources();
    let program: Program = env.compile(sources.first()?).ok()?;
    let root = program.expression();
    if visit(root, &|e| {
        matches!(&e.expr, Expr::Call(call) if call.func_name == "move"
        && call.args.get(1).is_some_and(|anchor| matches!(&anchor.expr,
            Expr::Call(a) if FILE_ANCHORS.contains(&a.func_name.as_str()))))
    }) {
        return Some(Ordering::Across);
    }
    ORDERING
        .into_iter()
        .find(|operation| {
            visit(
                root,
                &|e| matches!(&e.expr, Expr::Call(call) if call.func_name == *operation),
            )
        })
        .map(Ordering::Within)
}

/// Whether `found` holds of the expression or any part of it.
fn visit(expr: &IdedExpr, found: &dyn Fn(&IdedExpr) -> bool) -> bool {
    found(expr) || children(expr).into_iter().any(|child| visit(child, found))
}
