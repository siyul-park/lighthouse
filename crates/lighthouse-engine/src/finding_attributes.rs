use lighthouse_model::ucm::Model;
use std::{collections::BTreeMap, path::Path};

use lighthouse_graph::Graph;
use lighthouse_model::{Diagnostic, ucm::SymbolId};
use lighthouse_plugin::{Pulling, Rule};
use serde_json::{Map, Value, json};

use crate::{Error, engine::Input};

/// What was known about the subject of each finding, frozen into the finding's
/// record so a later review can snapshot it without reading the code again.
pub(crate) struct FindingAttributes<'a> {
    project: &'a dyn Model,
    graph: &'a Graph,
    /// What measures the code, when a selected rule reads `metrics`.
    measuring: Option<&'a dyn Pulling>,
    lines: BTreeMap<&'a Path, usize>,
}

impl<'a> FindingAttributes<'a> {
    pub(crate) fn new(
        (project, graph): (&'a dyn Model, &'a Graph),
        (pulling, rules): (Option<&'a dyn Pulling>, &[&dyn Rule]),
        inputs: &'a [Input],
    ) -> Self {
        let measured = rules.iter().any(|rule| {
            rule.reads()
                .is_some_and(|(_, reads)| reads.dynamic || reads.fields.contains("metrics"))
        });
        let lines = inputs
            .iter()
            .map(|i| (i.file.path.as_path(), i.text.lines().count()))
            .collect();
        Self {
            project,
            graph,
            measuring: pulling.filter(|_| measured),
            lines,
        }
    }

    /// The language of the file. For a finding about a symbol, its shape
    /// (kind, visibility, owner, callers split by module, callees), function
    /// summary and measures; for any other finding, the file's size and the
    /// measures of the file.
    pub(crate) fn of(&self, diagnostic: &Diagnostic) -> Result<Value, Error> {
        let mut attributes = Map::new();
        if let Some(file) = self.project.file(&diagnostic.file) {
            attributes.insert("language".to_owned(), json!(file.lang));
        }
        match diagnostic.symbol.as_deref().and_then(SymbolId::parse) {
            Some(id) => attributes.extend(self.symbol_attributes(&id, &diagnostic.file)?),
            None => {
                attributes.insert("file".to_owned(), self.file_attributes(&diagnostic.file)?);
            }
        }
        Ok(Value::Object(attributes))
    }

    fn file_attributes(&self, file: &Path) -> Result<Value, Error> {
        let symbols: Vec<_> = self.project.symbols_in(file).collect();
        let functions = symbols
            .iter()
            .filter(|s| self.project.function(&s.id).is_some())
            .count();
        let record = self.project.file(file);
        let key = file.to_string_lossy();
        Ok(json!({
            "path": key.replace('\\', "/"),
            "lines": self.lines.get(file),
            "symbols": symbols.len(),
            "functions": functions,
            "test": record.map(|f| f.test),
            "generated": record.map(|f| f.generated),
            "measures": self.measures(file, None)?,
        }))
    }

    fn symbol_attributes(&self, id: &SymbolId, file: &Path) -> Result<Map<String, Value>, Error> {
        let mut attributes = Map::new();
        if let Some(symbol) = self.project.symbol(id) {
            attributes.insert("kind".to_owned(), json!(symbol.kind));
            attributes.insert("visibility".to_owned(), json!(symbol.visibility));
            attributes.insert("owner".to_owned(), json!(symbol.owner));
        }
        let callers = self.project.callers(id);
        let same_module = callers.iter().filter(|c| c.module() == id.module()).count();
        attributes.insert("callers".to_owned(), json!(callers.len()));
        attributes.insert("callers_same_module".to_owned(), json!(same_module));
        attributes.insert(
            "callers_other_module".to_owned(),
            json!(callers.len() - same_module),
        );
        attributes.insert("callees".to_owned(), json!(self.project.callees(id).len()));
        if let Some(summary) = self.project.function(id) {
            attributes.insert(
                "function".to_owned(),
                json!({
                    "statements": summary.statements,
                    "top_level": summary.top_level,
                    "params": summary.params,
                    "returns": summary.returns,
                    "max_nesting": summary.max_nesting,
                    "tokens": summary.tokens,
                }),
            );
        }
        attributes.insert("measures".to_owned(), self.measures(file, Some(id))?);
        Ok(attributes)
    }

    /// Only of a file that is checked: no other is measured for a record.
    fn measures(&self, file: &Path, symbol: Option<&SymbolId>) -> Result<Value, Error> {
        let measures = match self.measuring {
            Some(pulling) if self.lines.contains_key(file) => {
                pulling.measures(self.graph, self.project, &file.to_string_lossy(), symbol)?
            }
            _ => Map::new(),
        };
        Ok(Value::Object(measures))
    }
}
