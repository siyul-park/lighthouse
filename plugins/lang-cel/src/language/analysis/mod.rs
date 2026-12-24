//! The references and calls of one CEL expression, as references of the code model
//! from the symbol that holds the expression, and the summary of its size.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use cel::common::ast::{CallExpr, ComprehensionExpr, EntryExpr, Expr, IdedEntryExpr, IdedExpr};
use lighthouse_model::{
    Span,
    ucm::{
        FunctionSummary, Node, Place, Reference, ReferenceKind, Resolution, Symbol, SymbolId,
        SymbolKind, Target,
    },
};
use lighthouse_plugin::CelLibraryManifest;

use super::source::{Part, VariableDecl};

mod metrics;
mod names;
mod spans;

use metrics::{Metrics, token_count};
pub(super) use names::{external_module, function_catalog};
use names::{external_symbol, library_target, standard_target};
use spans::{call_span, expr_span, field_span};

/// Root values supplied by check, fix and recipe contexts, not by the host file.
const CONTEXT_VARIABLES: [&str; 12] = [
    "object",
    "params",
    "variables",
    "request",
    "symbol",
    "func",
    "reference",
    "module",
    "node",
    "line",
    "tools",
    "item",
];

/// The root of the value variables of a rule: `variables.<name>`.
const VARIABLES: &str = "variables";

/// The root of the params of a rule or an attribute: `params.<key>`.
const PARAMS: &str = "params";

/// What the expressions of one file resolve their names against, and the
/// symbols of functions outside the project they found on the way.
pub(super) struct Analysis<'a> {
    variables: &'a [VariableDecl],
    libraries: &'a [CelLibraryManifest],
    external: &'a mut BTreeMap<SymbolId, (Symbol, Place)>,
    /// The blocks of the document that hold an expression or a variable.
    blocks: BTreeSet<String>,
}

/// One expression to analyze: its program and text, the symbol that holds it,
/// and the document it belongs to.
struct Expression<'e> {
    program: &'e cel::Program,
    mapped: &'e Part<'e>,
    from: &'e SymbolId,
    doc_id: &'e str,
    /// The block that holds it, resolved: a fix reads the variables of the
    /// check that judges its language.
    scopes: Vec<String>,
}

/// The symbol a call resolves to.
struct Resolved {
    id: SymbolId,
    resolution: Resolution,
    /// The call is made on the namespace of its function: its target is no
    /// value to walk.
    namespaced: bool,
}

impl<'a> Analysis<'a> {
    pub(super) fn new(
        variables: &'a [VariableDecl],
        libraries: &'a [CelLibraryManifest],
        external: &'a mut BTreeMap<SymbolId, (Symbol, Place)>,
    ) -> Self {
        Self {
            variables,
            libraries,
            external,
            blocks: BTreeSet::new(),
        }
    }

    /// The same, knowing which blocks the document has.
    pub(super) fn blocks(self, blocks: BTreeSet<String>) -> Self {
        Self { blocks, ..self }
    }

    pub(super) fn run(
        &mut self,
        program: &cel::Program,
        mapped: &Part,
        from: &SymbolId,
        (doc_id, scope): (&str, &str),
    ) -> Result<(FunctionSummary, Vec<Reference>), String> {
        let scopes = self.effective(scope);
        let mut summary = Metrics::of(program.expression()).summary(
            from.clone(),
            token_count(mapped.text),
            self.forwards_to(program, from, (doc_id, &scopes)),
        );
        summary.signature.results[0].text = metrics::result_type(program.expression()).to_owned();
        let at = Expression {
            program,
            mapped,
            from,
            doc_id,
            scopes,
        };
        let mut references = Vec::new();
        self.walk(&at, program.expression(), &HashSet::new(), &mut references)?;
        Ok((summary, references))
    }

    /// The blocks whose variables an expression in `scope` reads: its own,
    /// and for a fix the check of its language, else the rule's own check, as
    /// `check_in` chooses. The rule's own fix serves every language, so it
    /// reads from the check of each that has no fix of its own.
    fn effective(&self, scope: &str) -> Vec<String> {
        let Some(base) = scope.strip_suffix("/fix") else {
            return vec![scope.to_owned()];
        };
        let own = format!("{base}/check");
        if let Some((spec, _)) = base.rsplit_once("/languages/") {
            return vec![if self.blocks.contains(&own) {
                own
            } else {
                format!("{spec}/check")
            }];
        }
        let languages = format!("{base}/languages/");
        let checks = self.blocks.iter().filter(|block| {
            // A language's own fix replaces the rule's.
            block
                .strip_suffix("/check")
                .filter(|language| language.starts_with(&languages))
                .is_some_and(|language| !self.blocks.contains(&format!("{language}/fix")))
        });
        std::iter::once(own).chain(checks.cloned()).collect()
    }

    /// The variable a variable only repeats, if it does.
    fn forwards_to(
        &self,
        program: &cel::Program,
        from: &SymbolId,
        (doc_id, scopes): (&str, &[String]),
    ) -> Option<Target> {
        self.variables
            .iter()
            .find(|variable| variable.id == *from && variable.doc_id == doc_id)?;
        let expression = program.expression();
        let name = match &expression.expr {
            Expr::Ident(name) => name.as_str(),
            _ => root_read(expression, VARIABLES)?,
        };
        let target = self
            .declared(name, (doc_id, scopes), SymbolKind::Var)
            .next()?;
        (target != *from).then(|| Target::Path(target.as_str().to_owned()))
    }

    /// The names of `kind` the document declares: for a variable, the one of
    /// each block the read is in (the first of any block, for a read outside
    /// every block), or else a param.
    fn declared<'s>(
        &'s self,
        name: &'s str,
        (doc_id, scopes): (&'s str, &'s [String]),
        kind: SymbolKind,
    ) -> impl Iterator<Item = SymbolId> + 's {
        // A param is the document's, not a block's: it is found once.
        let scopes = match kind {
            SymbolKind::Var => scopes,
            _ => &scopes[..scopes.len().min(1)],
        };
        scopes.iter().filter_map(move |scope| {
            self.variables
                .iter()
                .find(|variable| {
                    variable.doc_id == doc_id
                        && variable.kind == kind
                        && variable.name == name
                        && (kind != SymbolKind::Var || scope.is_empty() || variable.scope == *scope)
                })
                .map(|variable| variable.id.clone())
        })
    }

    fn walk(
        &mut self,
        at: &Expression,
        expr: &IdedExpr,
        bound: &HashSet<String>,
        references: &mut Vec<Reference>,
    ) -> Result<(), String> {
        match &expr.expr {
            Expr::Ident(name) => self.walk_ident(at, expr, name, bound, references),
            Expr::Call(call) => self.walk_call(at, expr, call, bound, references),
            Expr::Comprehension(comp) => self.walk_comprehension(at, comp, bound, references),
            Expr::Select(_) => self.walk_select(at, expr, bound, references),
            Expr::List(list) => list
                .elements
                .iter()
                .try_for_each(|item| self.walk(at, item, bound, references)),
            Expr::Map(map) => self.walk_entries(at, &map.entries, bound, references),
            Expr::Struct(object) => self.walk_entries(at, &object.entries, bound, references),
            Expr::Literal(_) | Expr::Unspecified => Ok(()),
        }
    }

    fn walk_ident(
        &mut self,
        at: &Expression,
        expr: &IdedExpr,
        name: &str,
        bound: &HashSet<String>,
        references: &mut Vec<Reference>,
    ) -> Result<(), String> {
        if name.starts_with('@') || bound.contains(name) {
            return Ok(());
        }
        let mut targets: Vec<_> = self
            .declared(name, (at.doc_id, &at.scopes), SymbolKind::Var)
            .map(|id| (id, Resolution::Syntactic))
            .collect();
        if targets.is_empty() {
            if CONTEXT_VARIABLES.contains(&name) {
                return Ok(());
            }
            targets.push((unresolved(name, SymbolKind::Var), Resolution::Heuristic));
        }
        let span = expr_span(at.program, expr, at.mapped)?;
        references.extend(targets.into_iter().map(|(id, resolution)| {
            reference(ReferenceKind::Read, at.from, &id, span.clone(), resolution)
        }));
        Ok(())
    }

    fn walk_call(
        &mut self,
        at: &Expression,
        expr: &IdedExpr,
        call: &CallExpr,
        bound: &HashSet<String>,
        references: &mut Vec<Reference>,
    ) -> Result<(), String> {
        let resolved = self.resolve_call(call);
        let namespaced = resolved.as_ref().is_some_and(|found| found.namespaced);
        if let Some(found) = resolved {
            references.push(reference(
                ReferenceKind::Call,
                at.from,
                &found.id,
                call_span(at.program, expr, call, at.mapped)?,
                found.resolution,
            ));
        }
        if let Some(target) = &call.target
            && !namespaced
        {
            self.walk(at, target, bound, references)?;
        }
        for arg in &call.args {
            self.walk(at, arg, bound, references)?;
        }
        Ok(())
    }

    /// What a call calls: a library function, a standard function, or, by its
    /// name alone, something unknown. None for an operator.
    fn resolve_call(&mut self, call: &CallExpr) -> Option<Resolved> {
        if call.func_name.starts_with('_') {
            return None;
        }
        let found = |id: SymbolId, namespaced| {
            Some(Resolved {
                id,
                resolution: Resolution::Syntactic,
                namespaced,
            })
        };
        if let Some(library) = library_target(call, self.libraries) {
            let id = library.symbol.0.id.clone();
            self.external.entry(id.clone()).or_insert(library.symbol);
            return found(id, library.namespaced);
        }
        if let Some(standard) = standard_target(call) {
            let id = standard.symbol.0.id.clone();
            self.external.entry(id.clone()).or_insert(standard.symbol);
            return found(id, standard.namespaced);
        }
        Some(Resolved {
            id: unresolved(&call.func_name, SymbolKind::Function),
            resolution: Resolution::Heuristic,
            namespaced: false,
        })
    }

    fn walk_comprehension(
        &mut self,
        at: &Expression,
        comp: &ComprehensionExpr,
        bound: &HashSet<String>,
        references: &mut Vec<Reference>,
    ) -> Result<(), String> {
        self.walk(at, &comp.iter_range, bound, references)?;
        self.walk(at, &comp.accu_init, bound, references)?;
        let mut nested = bound.clone();
        nested.insert(comp.iter_var.clone());
        if let Some(var) = &comp.iter_var2 {
            nested.insert(var.clone());
        }
        nested.insert(comp.accu_var.clone());
        self.walk(at, &comp.loop_cond, &nested, references)?;
        self.walk(at, &comp.loop_step, &nested, references)?;
        self.walk(at, &comp.result, &nested, references)?;
        Ok(())
    }

    fn walk_select(
        &mut self,
        at: &Expression,
        expr: &IdedExpr,
        bound: &HashSet<String>,
        references: &mut Vec<Reference>,
    ) -> Result<(), String> {
        let Expr::Select(select) = &expr.expr else {
            return Ok(());
        };
        let targets = self.declared_read(expr, bound, (at.doc_id, &at.scopes));
        if !targets.is_empty() {
            let span = field_span(at.program, expr, &select.field, at.mapped)?;
            references.extend(targets.iter().map(|id| {
                reference(
                    ReferenceKind::Read,
                    at.from,
                    id,
                    span.clone(),
                    Resolution::Syntactic,
                )
            }));
            return Ok(());
        }
        self.walk(at, &select.operand, bound, references)?;
        let id = SymbolId::new("cel/fields", &[], &select.field, SymbolKind::Field);
        self.external
            .entry(id.clone())
            .or_insert_with(|| external_symbol(id.clone(), SymbolKind::Field, &select.field, None));
        references.push(reference(
            ReferenceKind::Read,
            at.from,
            &id,
            field_span(at.program, expr, &select.field, at.mapped)?,
            Resolution::Syntactic,
        ));
        Ok(())
    }

    /// What `variables.<name>` or `params.<key>` reads, when the document
    /// declares it and no macro variable hides the root.
    fn declared_read(
        &self,
        expr: &IdedExpr,
        bound: &HashSet<String>,
        at: (&str, &[String]),
    ) -> Vec<SymbolId> {
        [(VARIABLES, SymbolKind::Var), (PARAMS, SymbolKind::Const)]
            .into_iter()
            .filter(|(root, _)| !bound.contains(*root))
            .find_map(|(root, kind)| {
                let name = root_read(expr, root)?;
                Some(self.declared(name, at, kind).collect::<Vec<_>>())
                    .filter(|ids| !ids.is_empty())
            })
            .unwrap_or_default()
    }

    fn walk_entries(
        &mut self,
        at: &Expression,
        entries: &[IdedEntryExpr],
        bound: &HashSet<String>,
        references: &mut Vec<Reference>,
    ) -> Result<(), String> {
        for entry in entries {
            match &entry.expr {
                EntryExpr::StructField(field) => self.walk(at, &field.value, bound, references),
                EntryExpr::MapEntry(entry) => {
                    self.walk(at, &entry.key, bound, references)?;
                    self.walk(at, &entry.value, bound, references)
                }
            }?;
        }
        Ok(())
    }
}

/// The symbol of a name that nothing declares.
fn unresolved(name: &str, kind: SymbolKind) -> SymbolId {
    SymbolId::new("cel/unresolved", &[], name, kind)
}

fn reference(
    kind: ReferenceKind,
    from: &SymbolId,
    to: &SymbolId,
    site: Span,
    resolution: Resolution,
) -> Reference {
    Reference {
        kind,
        from: Node::Symbol(from.clone()),
        to: Target::Path(to.as_str().to_owned()),
        resolution,
        span: site,
        when: Default::default(),
        external: false,
        arguments: Vec::new(),
    }
}

/// The name `<root>.<name>` reads, if the expression is that read.
fn root_read<'e>(expr: &'e IdedExpr, root: &str) -> Option<&'e str> {
    let Expr::Select(select) = &expr.expr else {
        return None;
    };
    matches!(&select.operand.expr, Expr::Ident(name) if name == root)
        .then_some(select.field.as_str())
}

#[cfg(test)]
mod tests;
