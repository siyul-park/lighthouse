use lighthouse_model::ucm::Model;
use std::{collections::BTreeMap, path::Path};

use lighthouse_model::{Diagnostic, ucm::SymbolId};
use lighthouse_plugin::Analyses;
use serde_json::{Map, Value, json};

use crate::engine::Input;

/// What the analysis knew about the subject of each finding, frozen into the
/// finding's record so a later review can snapshot it without re-analysis.
pub(crate) struct FindingAttributes<'a> {
    project: &'a dyn Model,
    /// Measured attributes (a map by symbol id, or a single value for a file) by
    /// the file key they were computed for; the empty key holds
    /// project-scope attributes.
    measured: BTreeMap<&'a str, Vec<(&'a str, &'a Value)>>,
    lines: BTreeMap<&'a Path, usize>,
}

impl<'a> FindingAttributes<'a> {
    pub(crate) fn new(project: &'a dyn Model, analyses: &'a Analyses, inputs: &'a [Input]) -> Self {
        let mut measured: BTreeMap<&str, Vec<(&str, &Value)>> = BTreeMap::new();
        for (analyzer, key, value) in analyses.iter() {
            measured.entry(key).or_default().push((analyzer, value));
        }
        let lines = inputs
            .iter()
            .map(|i| (i.file.path.as_path(), i.text.lines().count()))
            .collect();
        Self {
            project,
            measured,
            lines,
        }
    }

    /// The language of the file. For a finding about a symbol, its shape
    /// (kind, visibility, owner, callers split by module, callees), function
    /// summary and the measures analyzers took of it; for any other finding,
    /// the file's size and the measures taken of the file.
    pub(crate) fn of(&self, diagnostic: &Diagnostic) -> Value {
        let mut attributes = Map::new();
        if let Some(file) = self.project.file(&diagnostic.file) {
            attributes.insert("language".to_owned(), json!(file.lang));
        }
        match diagnostic.symbol.as_deref().and_then(SymbolId::parse) {
            Some(id) => attributes.extend(self.symbol_attributes(&id, &diagnostic.file)),
            None => {
                attributes.insert("file".to_owned(), self.file_attributes(&diagnostic.file));
            }
        }
        Value::Object(attributes)
    }

    fn file_attributes(&self, file: &Path) -> Value {
        let symbols: Vec<_> = self.project.symbols_in(file).collect();
        let functions = symbols
            .iter()
            .filter(|s| self.project.function(&s.id).is_some())
            .count();
        let record = self.project.file(file);
        let key = file.to_string_lossy();
        let mut measures = Map::new();
        for (analyzer, value) in self.measured.get(key.as_ref()).into_iter().flatten() {
            if !is_symbol_map(value) {
                measures.insert((*analyzer).to_owned(), (*value).clone());
            }
        }
        json!({
            "path": key.replace('\\', "/"),
            "lines": self.lines.get(file),
            "symbols": symbols.len(),
            "functions": functions,
            "test": record.map(|f| f.test),
            "generated": record.map(|f| f.generated),
            "measures": measures,
        })
    }

    fn symbol_attributes(&self, id: &SymbolId, file: &Path) -> Map<String, Value> {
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
        attributes.insert("measures".to_owned(), self.measures(id, file));
        attributes
    }

    fn measures(&self, id: &SymbolId, file: &Path) -> Value {
        let keys = [file.to_string_lossy().into_owned(), String::new()];
        let mut measures = Map::new();
        for key in &keys {
            for (analyzer, value) in self.measured.get(key.as_str()).into_iter().flatten() {
                if let Some(measured) = value.get(id.as_str()) {
                    measures.insert((*analyzer).to_owned(), measured.clone());
                }
            }
        }
        Value::Object(measures)
    }
}

/// Whether an attribute is a map of measurements by symbol rather than a value
/// about the file itself.
fn is_symbol_map(value: &Value) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().all(|key| SymbolId::parse(key).is_some()))
}
