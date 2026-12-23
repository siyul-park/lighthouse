//! The attributes of the code model as queries of the graph: `aggregate` is an
//! index over the whole project, `index` its projection onto one key (what a
//! attribute reads of it, so that an edit that leaves the entry as it was leaves the
//! attribute green), and `attribute` the values of the subjects of one kind in one file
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
use lighthouse_plugin::{Pulling, Queries, Reads, Rule, TestNaming, Workspace};
use serde::{Deserialize, Serialize};

use crate::{
    Composition,
    attribute::{self, Attributes},
};
use crate::{
    builder::{
        Over,
        call_cycle::call_cycles,
        comment_subject,
        homonyms::names,
        imports::imports,
        subjects, tests,
        users::{Use, users},
    },
    indexes::{
        CALL_CYCLES, CREDITED, IMPORTS, MODULE, NAMES, Queried, TESTS, USERS, credit_of, of_file,
        tests_of,
    },
    metrics::{MEASURES, Measures, measures},
    naming::{Credited, credited},
    native::{Built, Data, NATIVE, Natives, attribute_of, class_for, class_of, subject_of},
};
use lighthouse_spec::{Catalog, SubjectKind};

/// What the rules of a class read of the subjects of a kind, by the class.
/// `Stable`.
pub static READS: Input<String, Reads> = Input::new("reads");
/// How the languages name their tests. `Stable`.
pub static CONVENTIONS: Input<(), Conventions> = Input::new("conventions");

pub static AGGREGATE: Query<Sort, Aggregate> = Query::new("aggregate", aggregate).transient();
/// Kept, unlike the others: a value the next process finds in the store is
/// not made again from the aggregate it reads.
pub static INDEX: Query<(String, String), Entry> = Query::new("index", index);
pub static SUBJECT: Query<(String, String, String), Natives> =
    Query::new("native", native).transient();
/// What is measured of the functions of a file.
pub static MEASURED: Query<String, BTreeMap<SymbolId, Measures>> = Query::new("measures", measured);

/// The conventions of the languages the attributes follow.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conventions {
    pub test_naming: BTreeMap<String, TestNaming>,
}

/// An index over the whole project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Aggregate {
    Users(BTreeMap<SymbolId, Vec<Use>>),
    Names(BTreeMap<String, Vec<SymbolId>>),
    Imports(BTreeMap<String, Vec<String>>),
    CallCycles(BTreeMap<String, Vec<String>>),
    Tests(BTreeMap<String, Vec<String>>),
    Modules(BTreeMap<String, Data>),
}

/// What an index says of one key.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Entry {
    Ids(Vec<SymbolId>),
    Strings(Vec<String>),
    Data(Option<Data>),
    Users(BTreeMap<SymbolId, Vec<Use>>),
    Bool(bool),
    Credited(Arc<Credited>),
}

/// The sorts of aggregate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sort {
    Users,
    Names,
    Imports,
    CallCycles,
    Tests,
    Modules,
}

impl Sort {
    /// The sort of aggregate the index `name` is a projection of.
    fn of(index: &str) -> Option<Self> {
        Some(match index {
            USERS => Self::Users,
            NAMES => Self::Names,
            IMPORTS => Self::Imports,
            CALL_CYCLES => Self::CallCycles,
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
            let (kind, class, id) = attribute_of(key);
            let built = self
                .graph
                .query(
                    &SUBJECT,
                    &(kind.to_owned(), class.to_owned(), id.to_owned()),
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
            return Ok(self
                .graph
                .query(&MEASURED, &key.to_owned())
                .map_err(broken)?);
        }
        let entry = self
            .graph
            .query(&INDEX, &(kind.to_owned(), key.to_owned()))
            .map_err(broken)?;
        Ok(match entry.as_ref() {
            Entry::Ids(v) => Arc::new(v.clone()),
            Entry::Strings(v) => Arc::new(v.clone()),
            Entry::Data(v) => Arc::new(v.clone()),
            Entry::Users(v) => Arc::new(v.clone()),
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
        files: &[&std::path::Path],
        params: BTreeMap<String, lighthouse_model::Params>,
    ) -> Result<(), Error> {
        crate::attribute::set_params(graph, files, params)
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
        MEASURED.register(graph)?;
        for (class, reads) in classes {
            graph.set_input(&READS, &class, reads, Durability::Stable)?;
        }
        let conventions = Conventions {
            test_naming: ws.test_naming.clone(),
        };
        graph.set_input(&CONVENTIONS, &(), conventions, Durability::Stable)
    }

    fn release(
        &self,
        graph: &Graph,
        (kind, reads): (&str, &Reads),
        file: &str,
    ) -> Result<(), Error> {
        let class = class_of(reads);
        let key = (
            kind.to_owned(),
            class_for(kind, &class).to_owned(),
            file.to_owned(),
        );
        graph.release(&SUBJECT, &key)
    }

    fn queries<'g>(&self, graph: &'g Graph) -> Box<dyn Queries + 'g> {
        Box::new(Pull::new(graph))
    }

    fn measures(
        &self,
        graph: &Graph,
        file: &str,
        symbol: Option<&SymbolId>,
    ) -> Result<serde_json::Map<String, serde_json::Value>, Error> {
        let found = match symbol {
            Some(id) => graph
                .query(&MEASURED, &file.to_owned())?
                .get(id)
                .map(serde_json::to_value)
                .transpose()
                .map_err(|e| Error::Encode(e.to_string()))?,
            None => {
                let held = Held::default();
                let view = View::new(graph, &held)?;
                view.file(Path::new(file))
                    .is_none()
                    .then_some(serde_json::Value::Null)
            }
        };
        Ok(found
            .map(|value| (MEASURES.to_owned(), value))
            .into_iter()
            .collect())
    }
}

pub(crate) fn workspace(graph: &Graph) -> Result<Workspace, Error> {
    let conventions = graph
        .input(&CONVENTIONS, &())?
        .map(|c| c.as_ref().clone())
        .unwrap_or_default();
    let mut ws = Workspace::new("");
    ws.test_naming = conventions.test_naming;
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
    let natives = if kind == SubjectKind::Comment.name() {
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

fn measured(graph: &Graph, file: &String) -> Result<BTreeMap<SymbolId, Measures>, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let found = measures(&view, Path::new(file));
    view.failure().map_or(Ok(found), Err)
}

fn aggregate(graph: &Graph, sort: &Sort) -> Result<Aggregate, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let model: &dyn Model = &view;
    let found = match sort {
        Sort::Users => Aggregate::Users(users(model)),
        Sort::Names => Aggregate::Names(names(model)),
        Sort::Imports => Aggregate::Imports(imports(model)),
        Sort::CallCycles => Aggregate::CallCycles(call_cycles(model)),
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
    let strings = |map: &BTreeMap<String, Vec<String>>| {
        Entry::Strings(map.get(key.as_str()).cloned().unwrap_or_default())
    };
    Ok(match (name.as_str(), aggregate.as_ref()) {
        (USERS, Aggregate::Users(map)) => {
            let held = Held::default();
            let view = View::new(graph, &held)?;
            let found = of_file(map, &view, key);
            return view.failure().map_or(Ok(Entry::Users(found)), Err);
        }
        (NAMES, Aggregate::Names(map)) => {
            Entry::Ids(map.get(key.as_str()).cloned().unwrap_or_default())
        }
        (IMPORTS, Aggregate::Imports(map)) | (CALL_CYCLES, Aggregate::CallCycles(map)) => {
            strings(map)
        }
        (MODULE, Aggregate::Modules(map)) => Entry::Data(map.get(key.as_str()).cloned()),
        (TESTS, Aggregate::Tests(roots)) => Entry::Strings(tests_of(roots, key)),
        _ => return Err(failed(format!("`{name}` is no index"))),
    })
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::Encode(error.to_string())
}
