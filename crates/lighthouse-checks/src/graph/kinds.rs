//! The attributes of the code model as queries of the graph: `aggregate` is an
//! index over the whole project, `index` its projection onto one key (what a
//! attribute reads of it, so that an edit that leaves the entry as it was leaves the
//! attribute green), and `attribute` the values of the subjects of one sort in one file
//! for what one class of rules read: the class is what a rule's expressions
//! read of the subject, so that a rule sees only what it asks for, and the
//! file is what an edit reaches. `reads` is what each class reads and
//! `conventions` how the languages name, both inputs, `Stable`.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
};

use lighthouse_graph::{Durability, Error, Graph, Input, Query, VERSION};
use lighthouse_model::ucm::{Held, Model, SymbolId, View};
use lighthouse_plugin::{ANALYSIS, Pulling, Queries, Reads, Rule, TestNaming, Workspace};
use serde::{Deserialize, Serialize};

use crate::{
    Composition,
    attribute::{self, Attributes},
};
use crate::{
    builder::{
        Over,
        call_cycle::call_cycles,
        cohesion::types,
        comment_subject,
        effective::{Takers, takers},
        homonyms::names,
        imports::imports,
        owned::owned,
        parent::{Used, Uses, parents},
        placement::placements,
        split::splits,
        subjects, tests,
    },
    indexes::{
        CALL_CYCLES, CREDITED, IMPORTS, Indexes, MODULE, NAMES, OWNED, PARENTS, PLACEMENT, Queried,
        SPLIT, TAKERS, TESTS, TYPES, USERS, credit_of, tests_of,
    },
    metrics::{MEASURES, Measures},
    naming::{Credited, credited},
    native::{
        Built, COMMENT, Data, NATIVE, Natives, attribute_of, class_for, class_of, subject_of,
    },
};
use lighthouse_spec::Catalog;

/// What the rules of a class read of the subjects of a sort, by the class.
/// `Stable`.
pub static READS: Input<String, Reads> = Input::new("reads");
/// How the languages name their tests and constructors. `Stable`.
pub static CONVENTIONS: Input<(), Conventions> = Input::new("conventions");

pub static AGGREGATE: Query<Sort, Aggregate> = Query::new("aggregate", aggregate).transient();
/// Kept, unlike the others: a value the next process finds in the store is
/// not made again from the aggregate it reads.
pub static INDEX: Query<(String, String), Entry> = Query::new("index", index);
pub static SUBJECT: Query<(String, String, String), Natives> =
    Query::new("native", native).transient();

/// The conventions of the languages the attributes follow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conventions {
    pub test_naming: BTreeMap<String, TestNaming>,
    pub constructors: BTreeMap<String, Vec<String>>,
}

/// An index over the whole project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Aggregate {
    Takers(Takers),
    Owned(BTreeMap<SymbolId, Vec<SymbolId>>),
    Names(BTreeMap<String, Vec<SymbolId>>),
    Imports(BTreeMap<String, Vec<String>>),
    CallCycles(BTreeMap<String, Vec<String>>),
    Types(BTreeMap<String, Vec<Data>>),
    Parents(Uses),
    Splits(BTreeMap<SymbolId, Data>),
    Placements(BTreeMap<SymbolId, Data>),
    Tests(BTreeMap<String, Vec<String>>),
    Modules(BTreeMap<String, Data>),
}

/// What an index says of one key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Entry {
    Ids(Vec<SymbolId>),
    Strings(Vec<String>),
    Natives(Vec<Data>),
    Data(Option<Data>),
    Used(Used),
    Bool(bool),
    Credited(Arc<Credited>),
}

/// The sorts of aggregate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    Takers,
    Owned,
    Names,
    Imports,
    CallCycles,
    Types,
    Parents,
    Splits,
    Placements,
    Tests,
    Modules,
}

impl Sort {
    /// The sort of aggregate the index `name` is a projection of.
    fn of(index: &str) -> Option<Self> {
        Some(match index {
            TAKERS | USERS => Self::Takers,
            OWNED => Self::Owned,
            NAMES => Self::Names,
            IMPORTS => Self::Imports,
            CALL_CYCLES => Self::CallCycles,
            TYPES => Self::Types,
            PARENTS => Self::Parents,
            SPLIT => Self::Splits,
            PLACEMENT => Self::Placements,
            TESTS => Self::Tests,
            MODULE => Self::Modules,
            _ => return None,
        })
    }
}

/// The queries of a graph, answered by its kinds.
pub struct Pull<'g> {
    graph: &'g Graph,
}

impl<'g> Pull<'g> {
    /// The queries of `graph`.
    pub fn new(graph: &'g Graph) -> Self {
        Self { graph }
    }
}

impl Queries for Pull<'_> {
    fn pull(
        &self,
        kind: &str,
        key: &str,
    ) -> Result<Arc<dyn Any + Send + Sync>, lighthouse_plugin::Error> {
        let broken = |e: Error| match e {
            Error::Incomplete(message) => lighthouse_plugin::Error::Incomplete(message),
            other => lighthouse_plugin::Error::Failed(other.to_string()),
        };
        if kind == NATIVE {
            let (sort, class, id) = attribute_of(key);
            let built = self
                .graph
                .query(
                    &SUBJECT,
                    &(sort.to_owned(), class.to_owned(), id.to_owned()),
                )
                .map_err(broken)?;
            return Ok(built);
        }
        if kind == crate::attribute::KIND {
            let (id, file) = subject_of(key).ok_or_else(|| {
                lighthouse_plugin::Error::Failed(format!("`{key}` is no attribute key"))
            })?;
            let values = crate::attribute::pulled(self.graph, id, file).map_err(broken)?;
            return Ok(values);
        }
        if kind == MEASURES {
            let (_, file) = subject_of(key).ok_or_else(|| {
                lighthouse_plugin::Error::Failed(format!("`{key}` is no key of `{MEASURES}`"))
            })?;
            let json = self
                .graph
                .query(&ANALYSIS, &(MEASURES.to_owned(), file.to_owned()))
                .map_err(broken)?;
            let measures: BTreeMap<SymbolId, Measures> = serde_json::from_str(&json)
                .map_err(|e| lighthouse_plugin::Error::Failed(e.to_string()))?;
            return Ok(Arc::new(measures));
        }
        let entry = self
            .graph
            .query(&INDEX, &(kind.to_owned(), key.to_owned()))
            .map_err(broken)?;
        Ok(match entry.as_ref() {
            Entry::Ids(v) => Arc::new(v.clone()),
            Entry::Strings(v) => Arc::new(v.clone()),
            Entry::Natives(v) => Arc::new(v.clone()),
            Entry::Data(v) => Arc::new(v.clone()),
            Entry::Used(v) => Arc::new(v.clone()),
            Entry::Bool(v) => Arc::new(*v),
            Entry::Credited(v) => v.clone(),
        })
    }
}

/// What the engine needs of the attributes: their inputs and the queries.
pub struct Pulls {
    attributes: Attributes,
}

impl Pulls {
    /// What the attributes of the checks of `catalog` are pulled with: its
    /// attributes, compiled once.
    pub(crate) fn of(comp: &Composition, catalog: &Catalog) -> Result<Arc<Self>, crate::Error> {
        Ok(Arc::new(Self {
            attributes: Attributes::new(comp, catalog)?,
        }))
    }

    pub(crate) fn attributes(&self) -> &Attributes {
        &self.attributes
    }
}

impl Pulling for Pulls {
    fn attribute_params(
        &self,
        graph: &mut Graph,
        id: &str,
        file: &std::path::Path,
        params: lighthouse_model::Options,
    ) -> Result<(), Error> {
        crate::attribute::set_params(graph, id, file, params)
    }

    fn inputs(&self, graph: &mut Graph, rules: &[&dyn Rule], ws: &Workspace) -> Result<(), Error> {
        self.attributes.declare(graph)?;
        let classes: BTreeMap<String, Reads> = rules
            .iter()
            .filter_map(|rule| rule.reads())
            .map(|(_, reads)| (class_of(&reads), reads))
            .collect();
        SUBJECT.register(graph)?;
        INDEX.register(graph)?;
        AGGREGATE.register(graph)?;
        for (class, reads) in classes {
            graph.set_input(&READS, &class, reads, Durability::Stable)?;
        }
        let conventions = Conventions {
            test_naming: ws.test_naming.clone(),
            constructors: ws.constructors.clone(),
        };
        graph.set_input(&CONVENTIONS, &(), conventions, Durability::Stable)
    }

    fn release(
        &self,
        graph: &Graph,
        (sort, reads): (&str, &Reads),
        file: &str,
    ) -> Result<(), Error> {
        let class = class_of(reads);
        let key = (
            sort.to_owned(),
            class_for(sort, &class).to_owned(),
            file.to_owned(),
        );
        graph.release(&SUBJECT, &key)
    }

    fn queries<'g>(&self, graph: &'g Graph) -> Box<dyn Queries + 'g> {
        Box::new(Pull::new(graph))
    }
}

pub(crate) fn workspace(graph: &Graph) -> Result<Workspace, Error> {
    let conventions = graph
        .input(&CONVENTIONS, &())?
        .map(|c| c.as_ref().clone())
        .unwrap_or_default();
    let mut ws = Workspace::new("");
    ws.test_naming = conventions.test_naming;
    ws.constructors = conventions.constructors;
    Ok(ws)
}

pub(crate) fn native(
    graph: &Graph,
    (kind, class, file): &(String, String, String),
) -> Result<Natives, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let reads = graph
        .input(&READS, class)?
        .map(|reads| reads.as_ref().clone())
        .unwrap_or_default();
    let ws = workspace(graph)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let pull = Pull::new(graph);
    let indexes = Queried::new(&pull);
    let over = Over {
        model: &view,
        indexes: &indexes,
        ws: &ws,
    };
    let path = Path::new(file);
    let natives = if kind == COMMENT {
        let text = lighthouse_spec::text(graph, file)?.unwrap_or_default();
        let text = text.as_str();
        view.comments_in(path)
            .enumerate()
            .map(|(at, comment)| {
                let native = comment_subject(over, comment, text).map_err(failed)?;
                Ok((format!("{at:08}"), Built::of(Some(native))))
            })
            .collect::<Result<Vec<_>, Error>>()?
    } else {
        let wanted: BTreeSet<String> = reads
            .related
            .iter()
            .flat_map(|level| level.attributes.iter().cloned())
            .collect();
        let refs = if wanted.is_empty() {
            Vec::new()
        } else {
            attribute::attributes_of(graph)?.refs_of(&wanted)
        };
        subjects(kind, over, &reads, path, Some((&refs, &pull)))
            .map_err(failed)?
            .into_iter()
            .map(|(id, native)| (id, Built::of(native)))
            .collect()
    };
    view.failure().map_or(Ok(Natives::of(natives)), Err)
}

fn aggregate(graph: &Graph, sort: &Sort) -> Result<Aggregate, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let model: &dyn Model = &view;
    let found = match sort {
        Sort::Takers => Aggregate::Takers(takers(model)),
        Sort::Owned => Aggregate::Owned(owned(model, &workspace(graph)?)),
        Sort::Names => Aggregate::Names(names(model)),
        Sort::Imports => Aggregate::Imports(imports(model)),
        Sort::CallCycles => Aggregate::CallCycles(call_cycles(model)),
        Sort::Types => Aggregate::Types(types(model)),
        Sort::Parents => Aggregate::Parents(parents(model)),
        Sort::Splits => Aggregate::Splits(splits(model)),
        Sort::Placements => {
            let ws = workspace(graph)?;
            let pull = Pull::new(graph);
            let indexes = Queried::new(&pull);
            let found = Aggregate::Placements(placements(model, &indexes, &ws));
            match indexes.failure() {
                Some(error) => return Err(failed(error.to_string())),
                None => found,
            }
        }
        Sort::Tests => Aggregate::Tests(tests(model)),
        Sort::Modules => Aggregate::Modules(crate::modules::values(model)),
    };
    view.failure().map_or(Ok(found), Err)
}

fn index(graph: &Graph, (name, key): &(String, String)) -> Result<Entry, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    if name == CREDITED {
        let held = Held::default();
        let view = View::new(graph, &held)?;
        let (prefix, modules) = credit_of(key);
        let found = credited(&view, prefix, &modules);
        return view
            .failure()
            .map_or(Ok(Entry::Credited(Arc::new(found))), Err);
    }
    let sort = Sort::of(name).ok_or_else(|| failed(format!("`{name}` is no index")))?;
    let aggregate = graph.query(&AGGREGATE, &sort)?;
    let id = || SymbolId::parse(key);
    let ids = |map: &BTreeMap<SymbolId, Vec<SymbolId>>| {
        Entry::Ids(
            id().and_then(|id| map.get(&id).cloned())
                .unwrap_or_default(),
        )
    };
    let strings = |map: &BTreeMap<String, Vec<String>>| {
        Entry::Strings(map.get(key.as_str()).cloned().unwrap_or_default())
    };
    Ok(match (name.as_str(), aggregate.as_ref()) {
        (TAKERS, Aggregate::Takers(t)) => {
            Entry::Ids(t.takers.get(key.as_str()).cloned().unwrap_or_default())
        }
        (USERS, Aggregate::Takers(t)) => ids(&t.users),
        (OWNED, Aggregate::Owned(map)) => ids(map),
        (NAMES, Aggregate::Names(map)) => {
            Entry::Ids(map.get(key.as_str()).cloned().unwrap_or_default())
        }
        (IMPORTS, Aggregate::Imports(map)) | (CALL_CYCLES, Aggregate::CallCycles(map)) => {
            strings(map)
        }
        (TYPES, Aggregate::Types(map)) => {
            Entry::Natives(map.get(key.as_str()).cloned().unwrap_or_default())
        }
        (PARENTS, Aggregate::Parents(uses)) => Entry::Used(uses.of(key)),
        (SPLIT, Aggregate::Splits(map)) => Entry::Data(id().and_then(|id| map.get(&id).cloned())),
        (PLACEMENT, Aggregate::Placements(map)) => {
            Entry::Data(id().and_then(|id| map.get(&id).cloned()))
        }
        (MODULE, Aggregate::Modules(map)) => Entry::Data(map.get(key.as_str()).cloned()),
        (TESTS, Aggregate::Tests(roots)) => Entry::Strings(tests_of(roots, key)),
        _ => return Err(failed(format!("`{name}` is no index"))),
    })
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Encode(error.to_string())
}
