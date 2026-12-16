//! The natives of the attribute registry: values a host or a provider
//! observes of a node of the code model, declared with their shape so that a
//! rule reads them as it reads an attribute.

use std::collections::BTreeSet;

use lighthouse_model::ucm::Capability;
use serde_json::Value;

use crate::AttributeSubject;

/// One native: a field of the nodes of `subject`, with its value's shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Native {
    pub subject: AttributeSubject,
    /// snake_case, as a rule reads it.
    pub field: String,
    pub description: String,
    /// The JSON Schema of the value.
    pub schema: Value,
    /// Changes whenever the shape or the extraction of the value does, so that
    /// the rules reading it are checked again; at least 1.
    pub version: u32,
    /// What the provider must be able to do for the value to exist.
    pub capability: Option<Capability>,
    pub languages: Languages,
    /// Where the meaning of the value comes from: a standard, a paper, or the
    /// doc that defines it.
    pub citation: String,
    pub by: Observer,
}

/// What defines a field of a subject: a native or an attribute written in CEL.
#[derive(Debug, Clone, PartialEq)]
pub enum Definition {
    Native(Native),
    Cel(crate::Attribute),
}

impl Definition {
    /// The subject the field belongs to.
    pub fn subject(&self) -> AttributeSubject {
        match self {
            Self::Native(n) => n.subject,
            Self::Cel(a) => a.subject,
        }
    }

    /// The name rules read it by.
    pub fn field(&self) -> &str {
        match self {
            Self::Native(n) => &n.field,
            Self::Cel(a) => &a.field,
        }
    }

    /// What it is, in a sentence.
    pub fn description(&self) -> &str {
        match self {
            Self::Native(n) => &n.description,
            Self::Cel(a) => &a.description,
        }
    }
}

/// Who observes a native.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observer {
    /// The host builds it from the code model.
    Host,
    /// The provider of this name states it of the files it analyzes.
    Provider(String),
}

/// The languages a native is observed in.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Languages {
    /// Every language.
    #[default]
    All,
    /// Only these.
    Only(BTreeSet<String>),
}

impl Languages {
    /// Whether the native is observed in `language`.
    pub fn includes(&self, language: &str) -> bool {
        match self {
            Self::All => true,
            Self::Only(set) => set.contains(language),
        }
    }
}
