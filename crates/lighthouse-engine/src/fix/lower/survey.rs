//! What the lowering of every operation on a file reads of the whole file:
//! the blank lines each scope sets its declarations apart by and the imports.
//! The nodes of a graph share it, so a round finds it once for a file however
//! many fixes the file has.

use std::{collections::BTreeMap, ops::Range, path::Path, sync::Arc};

use lighthouse_graph::{Error, Graph, Query, VERSION};
use lighthouse_model::ucm::{Held, Node, SymbolId, View};
use lighthouse_plugin::Runtime;
use serde::{Deserialize, Serialize};

use super::{Lowerer, Reading, Sources, spacing};

/// The survey of a file, by its path.
static SURVEY: Query<String, Survey> = Query::new("survey", survey).transient();

/// The bracket and the declaration a scope is in.
type Scope = (Option<usize>, Option<SymbolId>);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Survey {
    /// Per scope of the file, by the bracket and the declaration it is in.
    separations: Vec<(Option<usize>, Option<SymbolId>, usize)>,
    /// See [`Lowerer::imports`].
    pub(super) imports: Vec<(Range<usize>, String)>,
}

impl Survey {
    /// The blank lines that set the declarations of a scope apart.
    pub(super) fn separation(&self, container: Option<usize>, scope: Option<&SymbolId>) -> usize {
        let found = self
            .separations
            .binary_search_by(|(c, s, _)| (c, s.as_ref()).cmp(&(&container, scope)));
        // A scope with no declaration of its own has no evidence.
        found.map_or(1, |at| self.separations[at].2)
    }
}

impl Lowerer<'_> {
    /// The survey of `file`: the one the graph shares, else made here.
    pub(super) fn survey(&self, file: &Path) -> Result<Arc<Survey>, String> {
        match self.sources.reading {
            Reading::Graph(graph) => graph
                .query(&SURVEY, &lighthouse_spec::key(file))
                .map_err(|e| format!("{}: {e}", file.display())),
            Reading::Round(_) => self.surveyed(file).map(Arc::new),
        }
    }

    fn surveyed(&self, file: &Path) -> Result<Survey, String> {
        let text = self.sources.text(file)?;
        let mut scopes: BTreeMap<Scope, Vec<Range<usize>>> = BTreeMap::new();
        for symbol in self.project.symbols_in(file) {
            let Ok(block) = self.block(&Node::Symbol(symbol.id.clone())) else {
                continue;
            };
            if block.group.is_none() {
                scopes
                    .entry((block.container, block.scope))
                    .or_default()
                    .push(block.carried);
            }
        }
        let separations = scopes
            .into_iter()
            .map(|((container, scope), mut spans)| {
                spans.sort_by_key(|s| s.start);
                spans.dedup();
                (container, scope, spacing::separation(&text, &spans))
            })
            .collect();
        Ok(Survey {
            separations,
            imports: self.imports(file, &text),
        })
    }
}

fn survey(graph: &Graph, file: &String) -> Result<Survey, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let runtime = Runtime::of(graph)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let sources = Sources::graph(&runtime.workspace().root, &view, graph);
    // A survey reads no reference of a symbol, so completeness is not asked.
    let complete = |_: &str| false;
    let made = Lowerer::new(&view, &sources, &complete).surveyed(Path::new(file));
    if let Some(error) = view.failure() {
        return Err(error);
    }
    made.map_err(Error::Encode)
}
