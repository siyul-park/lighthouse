//! The natives of the attribute registry: values a host or a provider
//! observes of a node of the code model, declared with their shape so that a
//! rule reads them as it reads an attribute.

use std::collections::BTreeSet;

use lighthouse_model::ucm::Capability;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::SubjectKind;
use crate::schema::{Shape, shape_of};

/// One native: a field of the nodes of `subject`, with its value's shape.
#[derive(Debug, Clone, PartialEq)]
pub struct Native {
    pub subject: SubjectKind,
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
    pub kind: NativeKind,
    /// The measurement behind keeping a value native although CEL computes
    /// it; `None` for every other.
    pub measured: Option<String>,
    pub by: Observer,
}

/// Which of the three kinds of value a native is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum NativeKind {
    /// A property or relation the parser, type checker, build configuration or
    /// text states directly.
    Observation,
    /// A metric a publication defines.
    Measure,
    /// A graph relation of unbounded depth over observations.
    Closure,
}

impl NativeKind {
    /// The name manifests and documents write.
    pub fn name(self) -> &'static str {
        match self {
            Self::Observation => "observation",
            Self::Measure => "measure",
            Self::Closure => "closure",
        }
    }
}

/// What defines a field of a subject: a native or an attribute written in CEL.
#[derive(Debug, Clone, PartialEq)]
pub enum Definition {
    Native(Native),
    Cel(crate::Attribute),
}

impl Definition {
    /// The subject the field belongs to.
    pub fn subject(&self) -> SubjectKind {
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

/// One value a plugin states of a node, declared in its manifest as
/// `[[spec.attributes]]`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NativeSpec {
    /// The kind of node the value is a field of.
    pub subject: SubjectKind,
    /// snake_case, as a rule reads it.
    #[schemars(regex(pattern = crate::name::SNAKE_CASE))]
    pub field: String,
    pub(crate) description: String,
    /// The JSON Schema of the value.
    pub schema: serde_json::Value,
    /// Moves whenever the shape or the extraction of the value does; at least 1.
    #[serde(default = "first_version")]
    pub(crate) version: u32,
    /// What the provider must be able to do for the value to exist.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) capability: Option<Capability>,
    /// Where the meaning of the value comes from: a standard, a paper, or the
    /// doc that defines it.
    pub(crate) citation: String,
    pub(crate) kind: NativeKind,
}

impl Native {
    /// The names under which the value holds a node, or the nodes, of
    /// `subject`, one of which may be null: the field, or the properties of the
    /// objects it holds.
    pub fn relations(&self, subject: SubjectKind) -> Vec<&str> {
        let is_node = |shape: &Shape<'_>| matches!(shape, Shape::Node(found) if *found == subject);
        let shape = shape_of(&self.schema, String::new());
        if is_node(&shape) {
            return vec![&self.field];
        }
        let Shape::Fields(schema, _) = shape else {
            return Vec::new();
        };
        schema["properties"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, property)| is_node(&shape_of(property, String::new())))
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

impl NativeSpec {
    /// The natives `declared` by `plugin`, in `languages`. Fails when one is
    /// invalid: a field that is not snake_case, a schema that does not
    /// compile, a subject attributes are not supported for, a version of 0, no
    /// description or citation, or a field declared twice.
    pub fn natives(
        declared: &[Self],
        plugin: &str,
        languages: &[String],
    ) -> Result<Vec<Native>, String> {
        let mut seen = BTreeSet::new();
        declared
            .iter()
            .map(|a| {
                let name = format!("{plugin}: attributes.{}.{}", a.subject.name(), a.field);
                if let Some(problem) = crate::name::problem(&a.field) {
                    return Err(format!("{name}: {problem}"));
                }
                if !a.subject.supported() {
                    return Err(format!(
                        "{name}: subject `{}` is not supported yet",
                        a.subject.name()
                    ));
                }
                if a.version == 0 || a.description.trim().is_empty() || a.citation.trim().is_empty()
                {
                    return Err(format!(
                        "{name}: a version of at least 1, a description and a citation are required"
                    ));
                }
                jsonschema::validator_for(&a.schema).map_err(|e| format!("{name}: schema: {e}"))?;
                if !seen.insert((a.subject, a.field.clone())) {
                    return Err(format!("{name}: declared twice"));
                }
                Ok(Native {
                    subject: a.subject,
                    field: a.field.clone(),
                    description: a.description.clone(),
                    schema: a.schema.clone(),
                    version: a.version,
                    capability: a.capability,
                    languages: Languages::Only(languages.iter().cloned().collect()),
                    citation: a.citation.clone(),
                    kind: a.kind,
                    measured: None,
                    by: Observer::Provider(plugin.to_owned()),
                })
            })
            .collect()
    }
}

fn first_version() -> u32 {
    1
}
