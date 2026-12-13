//! What a decision reads of attributes: found from the fields its expressions
//! read of nodes, once its catalog is sealed.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;

use crate::{AttributeSubject, FieldRead};

/// The attributes one decision reads. Empty for a decision that reads none,
/// which then means and is revised exactly as before attributes existed.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttributeUse {
    /// The fields the decision's expressions read of nodes.
    pub(crate) reads: Vec<FieldRead>,
    /// The kind of node the decision selects, when it is one an attribute can
    /// be a field of.
    pub(crate) select: Option<AttributeSubject>,
    /// The attributes the expressions read, with what a reader needs to inject
    /// each.
    pub(crate) refs: Vec<AttributeRef>,
    /// Those and the ones they read in their turn, through any block.
    pub(crate) closure: Vec<String>,
    /// The same as each language's blocks read them, by language (`""`: the
    /// attributes' own blocks).
    pub(crate) closures: BTreeMap<String, Vec<String>>,
    pub(crate) meaning: Option<Value>,
    pub(crate) revision: Option<Value>,
    /// How the attributes compute in each language: the blocks that compute
    /// them there, by language (`""`: the attributes' own blocks).
    pub(crate) revisions: BTreeMap<String, Value>,
}

/// One attribute a decision reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeRef {
    pub id: String,
    pub field: String,
    pub subject: AttributeSubject,
}

impl AttributeUse {
    /// The attributes read directly, with their fields and subjects.
    pub fn refs(&self) -> &[AttributeRef] {
        &self.refs
    }

    /// The attributes read directly, by id.
    pub fn direct(&self) -> Vec<&str> {
        self.refs.iter().map(|r| r.id.as_str()).collect()
    }

    /// The attributes read directly or through others, by id.
    pub fn closure(&self) -> &[String] {
        &self.closure
    }

    /// The attributes read directly or through others by the blocks that
    /// compute them in `language`.
    pub fn closure_in(&self, language: &str) -> &[String] {
        self.closures
            .get(language)
            .or_else(|| self.closures.get(""))
            .map_or(&[], Vec::as_slice)
    }

    /// The fields of the attributes read directly: what the expressions of the
    /// decision read that is no field of the model.
    pub fn fields(&self) -> BTreeSet<String> {
        self.refs.iter().map(|r| r.field.clone()).collect()
    }

    /// What the attributes mean, none when there are none.
    pub fn meaning(&self) -> Option<&Value> {
        self.meaning.as_ref()
    }

    /// How the attributes compute in every language, none when there are none.
    pub fn revision(&self) -> Option<&Value> {
        self.revision.as_ref()
    }

    /// How the attributes compute in `language`: only the blocks that compute
    /// them there; none when there are none.
    pub fn revision_in(&self, language: &str) -> Option<&Value> {
        self.revisions
            .get(language)
            .or_else(|| self.revisions.get(""))
    }
}
