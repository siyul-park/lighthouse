//! Where the value an expression reads a field of comes from: the one walk
//! that tells a read of a node of the model from a read of data (the params,
//! the variables, the context of the run, the value of an attribute). Checks
//! build attributes from it, and the catalog finds the attributes a rule reads
//! from it, so the two never disagree.

use std::collections::BTreeSet;

use cel::common::ast::{
    ComprehensionExpr, Expr, IdedExpr, LiteralValue,
    operators::{INDEX, OPT_INDEX, OPT_SELECT},
};

use crate::{OBJECT, PARAMS, REQUEST, VARIABLES, is_empty_list};

/// The origins of the values of an expression being walked: which fields are
/// attributes, and the names a comprehension binds to data.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Origins {
    /// The fields of the attributes: a value read of a node by one of them is
    /// derived, not a field of the model.
    attributes: BTreeSet<String>,
    /// The names being walked that a comprehension binds to data: what they
    /// read is data too.
    bound: Vec<(String, Origin)>,
}

/// Where the value an expression reads a field of comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// The `params` or a field of them: data, never nodes; a dynamic key into
    /// them reads no field.
    Params,
    /// `variables`: its fields are the check's variables.
    Variables,
    /// `request`: its fields are the context of the run.
    Request,
    /// A value derived by an attribute, and what is read beneath it: data,
    /// never a field of the model.
    Attribute,
    /// Anything else: a node of the model.
    Node,
}

impl Origins {
    /// The origins in expressions that may read the `attributes` fields.
    pub fn new(attributes: BTreeSet<String>) -> Self {
        Self {
            attributes,
            bound: Vec::new(),
        }
    }

    /// The same attributes, with nothing bound: what a node related to
    /// another is read with.
    #[must_use]
    pub fn unbound(&self) -> Self {
        Self::new(self.attributes.clone())
    }

    /// Whether `field` is the field of an attribute.
    pub fn has(&self, field: &str) -> bool {
        self.attributes.contains(field)
    }

    /// Where the value `expr` comes from.
    pub fn origin(&self, expr: &IdedExpr) -> Origin {
        if rooted_in(expr, PARAMS) {
            Origin::Params
        } else if is_root(expr, VARIABLES) {
            Origin::Variables
        } else if is_root(expr, REQUEST) {
            Origin::Request
        } else if self.is_attribute(expr) {
            Origin::Attribute
        } else if let Expr::Ident(name) = &expr.expr
            && let Some((_, origin)) = self.bound.iter().rev().find(|(bound, _)| bound == name)
        {
            *origin
        } else {
            Origin::Node
        }
    }

    /// Binds the names `comprehension` introduces to the data it runs over,
    /// and tells where to stop (see [`leave`](Self::leave)). What runs over
    /// the params or the value of an attribute holds data; what runs over a
    /// variable may hold nodes, so it is not bound.
    pub fn enter(&mut self, comprehension: &ComprehensionExpr) -> usize {
        let mark = self.bound.len();
        let data = |origin| matches!(origin, Origin::Params | Origin::Attribute);
        let range = self.origin(&comprehension.iter_range);
        if data(range) {
            self.bound.push((comprehension.iter_var.clone(), range));
            if let Some(second) = &comprehension.iter_var2 {
                self.bound.push((second.clone(), range));
            }
        }
        if is_empty_list(&comprehension.iter_range) {
            let init = self.origin(&comprehension.accu_init);
            if data(init) {
                self.bound.push((comprehension.accu_var.clone(), init));
            }
        }
        mark
    }

    /// Unbinds what [`enter`](Self::enter) bound since `mark`.
    pub fn leave(&mut self, mark: usize) {
        self.bound.truncate(mark);
    }

    /// Whether `expr` is the value of an attribute of a node, or something
    /// read beneath one.
    fn is_attribute(&self, expr: &IdedExpr) -> bool {
        let (name, operand) = match &expr.expr {
            Expr::Select(select) => (Some(select.field.as_str()), &*select.operand),
            Expr::Call(call) if is_keyed(&call.func_name) => {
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
}

/// Whether the expression is the root `root` itself.
pub fn is_root(expr: &IdedExpr, root: &str) -> bool {
    matches!(&expr.expr, Expr::Ident(name) if name == root)
}

/// Whether the expression is the root `root` or a field of it, at any depth.
pub fn rooted_in(expr: &IdedExpr, root: &str) -> bool {
    match &expr.expr {
        Expr::Ident(name) => name == root,
        Expr::Select(select) => rooted_in(&select.operand, root),
        Expr::Call(call) if is_keyed(&call.func_name) => {
            call.args.first().is_some_and(|a| rooted_in(a, root))
                || call.target.as_deref().is_some_and(|t| rooted_in(t, root))
        }
        _ => false,
    }
}

/// Whether the expression is the node the check is about: the `object`, or
/// the file of the run, which is the subject of the file it is read from.
pub fn is_subject(expr: &IdedExpr) -> bool {
    match &expr.expr {
        Expr::Ident(name) => name == OBJECT,
        Expr::Select(select) => select.field == "file" && is_root(&select.operand, REQUEST),
        _ => false,
    }
}

/// Whether the function is the one that reads a field by key: `a['k']`,
/// `a[?'k']` or `a.?k`.
pub(crate) fn is_keyed(name: &str) -> bool {
    matches!(name, INDEX | OPT_INDEX | OPT_SELECT)
}
