//! What a decision reads of attributes: found from the fields its expressions
//! read of nodes, once its catalog is sealed.

use std::collections::BTreeSet;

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
    /// The attributes the expressions read, by id.
    pub(crate) direct: Vec<String>,
    /// The same, with what a reader needs to inject each.
    pub(crate) refs: Vec<AttributeRef>,
    /// Their fields.
    pub(crate) fields: BTreeSet<String>,
    /// Those and the ones they read in their turn.
    pub(crate) closure: Vec<String>,
    pub(crate) meaning: Option<Value>,
    pub(crate) revision: Option<Value>,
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
    pub fn direct(&self) -> &[String] {
        &self.direct
    }

    /// The attributes read directly or through others, by id.
    pub fn closure(&self) -> &[String] {
        &self.closure
    }

    /// The fields of the attributes read directly: what the expressions of the
    /// decision read that is no field of the model.
    pub fn fields(&self) -> &BTreeSet<String> {
        &self.fields
    }

    /// What the attributes mean, none when there are none.
    pub fn meaning(&self) -> Option<&Value> {
        self.meaning.as_ref()
    }

    /// How the attributes compute, none when there are none.
    pub fn revision(&self) -> Option<&Value> {
        self.revision.as_ref()
    }
}
