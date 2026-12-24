pub mod propagation;

use std::{collections::BTreeMap, path::Path};

use lighthouse_model::ucm::{CodeModel, FlowKind, FunctionSummary, Symbol, SymbolId, SymbolKind};
use serde::{Deserialize, Serialize};

/// The name of the [`Measures`] of a function: the query that pulls those of a
/// file, and their key in the record of a finding.
pub(crate) const MEASURES: &str = "metrics/function";

/// What is measured of one function.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measures {
    /// Lines of the declaration, inclusive of both ends.
    pub lines: u32,
    pub statements: u32,
    /// McCabe 1976: one path plus every decision point. Each `if`, `else if`,
    /// loop and handler counts one, a switch counts its non-default arms, and
    /// every boolean operator counts one.
    pub cyclomatic: u32,
    /// Cognitive Complexity (Campbell, SonarSource 2018): constructs that
    /// break linear flow add 1 and, for structures that nest, the nesting
    /// level at which they occur; `else if`, `else`, jumps, boolean operator
    /// runs and recursion add 1 flat.
    pub cognitive: u32,
    /// The deepest nesting level.
    pub nesting: u32,
    /// Direct fan-in and fan-out (Henry and Kafura 1981) among the functions
    /// and methods of its module; calls from test files do not count.
    pub fan_in: u32,
    pub fan_out: u32,
}

impl Measures {
    /// Measures `symbol`, whose summary is `summary`.
    pub fn of(project: &dyn CodeModel, symbol: &Symbol, summary: &FunctionSummary) -> Self {
        let (mut cyclomatic, mut cognitive) = (1, 0);
        for flow in &summary.flow {
            cyclomatic += match flow.kind {
                FlowKind::If | FlowKind::ElseIf | FlowKind::Loop | FlowKind::Catch => 1,
                FlowKind::Switch => flow.arms,
                FlowKind::Logic => flow.operators,
                FlowKind::Else | FlowKind::Jump | FlowKind::Recursion | FlowKind::Assert => 0,
            };
            cognitive += match flow.kind {
                FlowKind::If | FlowKind::Switch | FlowKind::Loop | FlowKind::Catch => {
                    1 + flow.nesting
                }
                FlowKind::ElseIf
                | FlowKind::Else
                | FlowKind::Jump
                | FlowKind::Logic
                | FlowKind::Recursion => 1,
                FlowKind::Assert => 0,
            };
        }
        let module = symbol.id.module();
        let callable = |id: &&SymbolId| {
            id.module() == module
                && project
                    .symbol(id)
                    .is_some_and(|s| matches!(s.kind, SymbolKind::Function | SymbolKind::Method))
        };
        let count = |ids: &[SymbolId], keep: &dyn Fn(&&SymbolId) -> bool| {
            u32::try_from(ids.iter().filter(callable).filter(keep).count()).unwrap_or(u32::MAX)
        };
        Self {
            lines: {
                let span = crate::base::span_of(project, &symbol.id);
                span.end.line - span.start.line + 1
            },
            statements: summary.statements,
            cyclomatic,
            cognitive,
            nesting: summary.max_nesting,
            fan_in: count(project.callers(&symbol.id), &|id| !project.in_test(id)),
            fan_out: count(project.callees(&symbol.id), &|_| true),
        }
    }
}

/// What is measured of the code declared in `file`, by symbol.
pub fn measures(model: &dyn CodeModel, file: &Path) -> BTreeMap<SymbolId, Measures> {
    model
        .symbols_in(file)
        .filter_map(|symbol| Some((symbol.id.clone(), measure(model, symbol)?)))
        .collect()
}

/// What is measured of `symbol`: a function, method or variable that has a
/// summary; `None` for any other.
pub(crate) fn measure(model: &dyn CodeModel, symbol: &Symbol) -> Option<Measures> {
    if !matches!(
        symbol.kind,
        SymbolKind::Function | SymbolKind::Method | SymbolKind::Var
    ) {
        return None;
    }
    let summary = model.function(&symbol.id)?;
    Some(Measures::of(model, symbol, summary))
}
