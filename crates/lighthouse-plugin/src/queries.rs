use std::{any::Any, collections::BTreeSet, sync::Arc};

use serde::{Deserialize, Serialize};

use lighthouse_graph::Graph;
use lighthouse_model::ucm::SymbolId;

use crate::{Error, Rule, Workspace};

/// What a run may ask of the query graph of the engine that runs it: the value
/// of the kind `kind` at `key`, which the caller knows the type of.
pub trait Queries: Sync {
    /// The value of `kind` at `key`.
    fn pull(&self, kind: &str, key: &str) -> Result<Arc<dyn Any + Send + Sync>, Error>;
}

/// What the attributes of rules are made of, supplied by the plugin that owns them:
/// the inputs they read, and the queries over the graph of the engine that
/// answer them.
pub trait Pulling: Any + Send + Sync {
    /// Sets the inputs the attributes of `rules` read.
    fn inputs(
        &self,
        graph: &mut Graph,
        rules: &[&dyn Rule],
        ws: &Workspace,
    ) -> Result<(), lighthouse_graph::Error>;

    /// Sets the params of attributes in force at each of `files`, by id.
    fn attribute_params(
        &self,
        graph: &mut Graph,
        files: &[&std::path::Path],
        params: std::collections::BTreeMap<String, lighthouse_model::Params>,
    ) -> Result<(), lighthouse_graph::Error>;

    /// Drops what `graph` holds in memory of the subjects of `file` that a
    /// rule reading the attributes `reads` of the subjects of kind `kind`
    /// pulled, once it is judged.
    fn release(
        &self,
        graph: &Graph,
        subjects: (&str, &Reads),
        file: &str,
    ) -> Result<(), lighthouse_graph::Error>;

    /// The queries over `graph` a rule may pull from.
    fn queries<'g>(&self, graph: &'g Graph) -> Box<dyn Queries + 'g>;

    /// What the record of a finding about `file` holds of its measures, by
    /// their names: those of `symbol`, or without one those of the file.
    fn measures(
        &self,
        graph: &Graph,
        model: &dyn lighthouse_model::ucm::Model,
        file: &str,
        symbol: Option<&SymbolId>,
    ) -> Result<serde_json::Map<String, serde_json::Value>, lighthouse_graph::Error>;
}

/// The queries of a run that has no graph: every pull fails.
pub struct NoQueries;

impl Queries for NoQueries {
    fn pull(&self, kind: &str, _: &str) -> Result<Arc<dyn Any + Send + Sync>, Error> {
        Err(Error::Failed(format!("`{kind}` is asked of no graph")))
    }
}

/// The fields of the model's values that the expressions of rules read: what
/// an attribute is built with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reads {
    pub fields: BTreeSet<String>,
    /// Some expression computes the name of the field it reads.
    pub dynamic: bool,
    /// What is read of the nodes related to the subject, one level for each
    /// hop away from it: the nodes `callers` holds, then theirs.
    pub related: Vec<Level>,
}

impl Reads {
    /// Adds what `other` reads.
    pub fn merge(&mut self, other: &Self) {
        self.fields.extend(other.fields.iter().cloned());
        self.dynamic |= other.dynamic;
        if self.related.len() < other.related.len() {
            self.related.resize(other.related.len(), Level::default());
        }
        for (level, other) in self.related.iter_mut().zip(&other.related) {
            level.merge(other);
        }
    }
}

/// What the expressions of rules read of the model's values at one distance
/// from the subject: the fields of the nodes, and the fields of them that
/// attributes define.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Level {
    pub fields: BTreeSet<String>,
    /// Some expression computes the name of the field it reads.
    pub dynamic: bool,
    /// The fields of the nodes that attributes derive.
    pub attributes: BTreeSet<String>,
}

impl Level {
    /// Adds what `other` reads.
    pub fn merge(&mut self, other: &Self) {
        self.fields.extend(other.fields.iter().cloned());
        self.dynamic |= other.dynamic;
        self.attributes.extend(other.attributes.iter().cloned());
    }
}
