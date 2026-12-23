//! What the search finds among the order rules in force for the files of a
//! project, told to the project's own rules that are members of a
//! contradiction.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_model::Document;
use lighthouse_spec::Rule;
use serde_json::{Value, json};

use super::{ContradictionSearch, Engine, Input, Unsearched};

/// What the search finds among the order rules in force, told to the
/// project's own rules that are members of it, by document.
pub(super) fn of(
    engine: &Engine,
    search: &ContradictionSearch,
    (inputs, documents): (&[Input], &[Document]),
    notices: &mut BTreeSet<String>,
) -> BTreeMap<String, Vec<Value>> {
    let mut entries: BTreeMap<String, Vec<Value>> = BTreeMap::new();
    let own = own_rules(search, documents);
    if own.is_empty() {
        return entries;
    }
    let catalog = &search.catalog;
    let mut guard = engine.lock_graph();
    let graph = engine.graph_in(&mut guard, notices);
    let mut unsearched = Unsearched::default();
    for cell in search.cells(engine, inputs, notices) {
        let found = search.search_cell(engine, graph, &cell);
        let mut tell = |key: String, value: Value| {
            let known = entries.entry(key).or_default();
            if !known.contains(&value) {
                known.push(value);
            }
        };
        for contradicted in &found.contradicted {
            for (key, value) in contradicted.entries(catalog, &own) {
                tell(key, value);
            }
        }
        notices.extend(found.lost_notice(&cell.0));
        unsearched.add(&cell.0, &found);
        if !found.incomplete.is_empty() {
            let members: Vec<&Rule> = cell.1.keys().filter_map(|id| catalog.rule(id)).collect();
            for (key, value) in incomplete_entries(&members, &own, &found.incomplete) {
                tell(key, value);
            }
        }
    }
    notices.extend(unsearched.notice());
    entries
}

/// The entry of a cell whose search is incomplete, for each rule of the
/// project in it: nothing is claimed, and the reasons are told.
pub(super) fn incomplete_entries(
    members: &[&Rule],
    own: &BTreeSet<&str>,
    reasons: &[String],
) -> Vec<(String, Value)> {
    members
        .iter()
        .filter(|d| own.contains(d.key()))
        .map(|d| {
            let entry = json!({
                "with": [],
                "kind": "order",
                "basis": "incomplete",
                "witness": null,
                "resolved": false,
                "reasons": reasons,
            });
            (d.key().to_owned(), entry)
        })
        .collect()
}

/// The rules of the catalog that the project's own documents are.
fn own_rules<'c>(search: &'c ContradictionSearch, documents: &[Document]) -> BTreeSet<&'c str> {
    documents
        .iter()
        .filter(|d| d.kind == "Rule")
        .filter_map(|d| search.catalog.rule(&d.name))
        .filter(|rule| search.orders(rule))
        .map(Rule::key)
        .collect()
}
