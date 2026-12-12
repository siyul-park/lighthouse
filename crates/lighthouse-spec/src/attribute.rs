//! The `Attribute` kind: a named value derived from facts (and other
//! attributes) for each node of one subject kind, read like a fact.

use std::{collections::BTreeMap, ops::Deref};

use lighthouse_model::{Metadata, Resource, Spec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{Env, Error, FieldRead, OptionsSchema, Variable, expression::compile_problem};

/// The names an attribute's field may not take: the roots of an expression and
/// the fields every node has.
pub const RESERVED_FIELDS: [&str; 8] = [
    "object",
    "syntax",
    "id",
    "kind",
    "type",
    "params",
    "variables",
    "request",
];

/// The spec of the `Attribute` kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributeSpec {
    /// The kind of node the attribute is a field of.
    pub subject: AttributeSubject,
    /// The name nodes of the subject read it by: snake_case, and no field of
    /// the node or of its ancestors kinds.
    pub field: String,
    pub description: String,
    /// What a project may tune, as a decision's `params`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<OptionsSchema>,
    /// How the value of a node is computed, for every language that has no
    /// `value` of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<AttributeValue>,
    /// What one language changes: the values of the params, and the block that
    /// computes the value there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub languages: BTreeMap<String, AttributeLanguage>,
}

impl Spec for AttributeSpec {
    const KIND: &'static str = "Attribute";
}

/// What an attribute is about: the kind of node it is a field of.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum AttributeSubject {
    File,
    Symbol,
    Function,
    Test,
    /// Not supported before FA-4.
    Comment,
    /// Not supported before FA-4.
    Directive,
    /// Not supported before FA-4.
    Module,
    /// Not supported before FA-4.
    Project,
    /// Not supported before FA-4.
    Edge,
    /// Not supported before FA-4.
    Event,
    /// Not supported before FA-4.
    Decision,
}

impl AttributeSubject {
    /// The spelling used in files and in messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Symbol => "symbol",
            Self::Function => "function",
            Self::Test => "test",
            Self::Comment => "comment",
            Self::Directive => "directive",
            Self::Module => "module",
            Self::Project => "project",
            Self::Edge => "edge",
            Self::Event => "event",
            Self::Decision => "decision",
        }
    }

    /// Whether attributes of this subject are supported: the nodes of one file
    /// that facts are built for. Comments and directives are not yet.
    pub(crate) fn supported(self) -> bool {
        matches!(
            self,
            Self::File | Self::Symbol | Self::Function | Self::Test
        )
    }

    /// Whether an attribute of this subject is a field of the nodes of `node`:
    /// the kind itself, and the kinds that are also symbols (a symbol
    /// attribute is a field of functions and tests, a function attribute of
    /// tests).
    pub(crate) fn covers(self, node: Self) -> bool {
        self == node
            || matches!(
                (self, node),
                (Self::Symbol, Self::Function | Self::Test) | (Self::Function, Self::Test)
            )
    }
}

/// What one language changes about an attribute.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributeLanguage {
    /// Values of the attribute's params that replace their defaults here.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
    /// The block that computes the value here, in place of the attribute's
    /// own: no merge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<AttributeValue>,
}

/// The computing block of an attribute: one kind selected by `type`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "kebab-case", deny_unknown_fields)]
pub enum AttributeValue {
    /// A CEL expression over `object`, `request`, `params` and `variables`.
    Cel(CelValue),
}

/// A CEL block: named intermediate values, then the expression that is the
/// value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CelValue {
    /// Named intermediate values, as a check's `variables`; function
    /// variables are allowed until they are removed from every kind.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    pub expression: String,
}

impl AttributeValue {
    /// The `type` as written.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Cel(_) => "cel",
        }
    }

    /// The block as CEL.
    pub fn cel(&self) -> &CelValue {
        match self {
            Self::Cel(cel) => cel,
        }
    }

    /// Every expression of the block, in order.
    pub(crate) fn sources(&self) -> Vec<&str> {
        let cel = self.cel();
        cel.variables
            .iter()
            .map(|v| v.expression.as_str())
            .chain([cel.expression.as_str()])
            .collect()
    }

    fn problem(&self, cel: &Env, what: &str) -> Option<String> {
        let block = self.cel();
        let mut seen = std::collections::BTreeSet::new();
        for variable in &block.variables {
            if let Some(problem) = variable.problem(cel) {
                return Some(format!("{what}: {problem}"));
            }
            if !seen.insert(variable.name.as_str()) {
                return Some(format!(
                    "{what}: variable `{}` is defined twice",
                    variable.name
                ));
            }
        }
        compile_problem(cel, &format!("{what} expression"), &block.expression)
    }
}

/// One `Attribute` document. `metadata.name` is its `<pack>/<name>` id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Attribute(
    Resource<AttributeSpec>,
    /// The fields the block expressions read of nodes, set when it is loaded.
    #[serde(skip)]
    Vec<FieldRead>,
);

impl Attribute {
    /// An attribute with this identity and content.
    pub(crate) fn new(metadata: Metadata, spec: AttributeSpec) -> Self {
        Self(Resource::new(metadata, spec), Vec::new())
    }

    /// The `<pack>/<name>` id.
    pub fn id(&self) -> &str {
        &self.0.metadata.name
    }

    /// The pack the attribute belongs to: the prefix of its id.
    pub fn pack(&self) -> &str {
        self.id().split_once('/').map_or("", |(pack, _)| pack)
    }

    /// The same attribute with what its blocks read of nodes.
    pub(crate) fn with_reads(mut self, reads: Vec<FieldRead>) -> Self {
        self.1 = reads;
        self
    }

    pub(crate) fn read_fields(&self) -> &[FieldRead] {
        &self.1
    }

    /// What the attribute says.
    pub fn spec(&self) -> &AttributeSpec {
        &self.0.spec
    }

    /// Every computing block: the attribute's own and the languages'.
    pub(crate) fn values(&self) -> impl Iterator<Item = (Option<&str>, &AttributeValue)> {
        self.value.iter().map(|v| (None, v)).chain(
            self.languages
                .iter()
                .filter_map(|(id, l)| l.value.as_ref().map(|v| (Some(id.as_str()), v))),
        )
    }

    /// Whether the attribute has a value for `language`: a block of its own
    /// there, or the default one. Without, what reads it is not applicable.
    pub fn has_value(&self, language: &str) -> bool {
        self.value.is_some()
            || self
                .languages
                .get(language)
                .is_some_and(|l| l.value.is_some())
    }

    /// Defaults filled in and configured keys checked against the declared
    /// params; `language` selects its values over the defaults.
    pub fn resolve_params(
        &self,
        configured: &Map<String, Value>,
        language: Option<&str>,
    ) -> Result<Map<String, Value>, Error> {
        let empty = OptionsSchema::default();
        let schema = self.params.as_ref().unwrap_or(&empty);
        let own = language
            .and_then(|l| self.languages.get(l))
            .map(|l| &l.params);
        crate::options::resolve(self.id(), schema, own, configured)
    }

    /// What the attribute means to a reader: its subject and field, the types
    /// and defaults of its params and the values each language sets. Never
    /// what a project configures, and never how the value is computed.
    pub(crate) fn meaning_content(&self) -> Value {
        let empty = OptionsSchema::default();
        let schema = self.params.as_ref().unwrap_or(&empty);
        let properties: Map<String, Value> = schema
            .properties
            .iter()
            .map(|(name, p)| (name.clone(), crate::decision::option_content(p)))
            .collect();
        let languages: Map<String, Value> = self
            .languages
            .iter()
            .filter(|(_, l)| !l.params.is_empty())
            .map(|(id, l)| (id.clone(), Value::Object(l.params.clone())))
            .collect();
        json!({
            "subject": self.subject,
            "field": self.field,
            "params": { "properties": properties, "languages": languages },
        })
    }

    /// What the value in `language` depends on besides the code: what the
    /// attribute means (subject, field, params) and the block that computes it
    /// there, the language's own or else the default.
    pub fn revision_in(&self, language: &str) -> Value {
        let block = self
            .languages
            .get(language)
            .and_then(|l| l.value.as_ref())
            .or(self.value.as_ref());
        json!({ "meaning": self.meaning_content(), "value": block })
    }

    /// How the value is computed, in every language.
    pub(crate) fn revision_content(&self) -> Value {
        json!({ "value": self.value, "languages": self.languages.iter()
            .filter_map(|(id, l)| l.value.as_ref().map(|v| (id.clone(), v)))
            .collect::<BTreeMap<_, _>>() })
    }

    /// What is wrong with the attribute on its own, described.
    pub(crate) fn problem(&self, cel: &Env) -> Option<String> {
        let spec = self.spec();
        let id = self.id();
        let Some((pack, name)) = id.split_once('/') else {
            return Some("an id is `<pack>/<name>`".to_owned());
        };
        if !kebab(pack) || !kebab(name) {
            return Some("an id is `<pack>/<name>`, both kebab-case".to_owned());
        }
        if !spec.subject.supported() {
            return Some(format!(
                "subject `{}` is not supported before FA-4",
                spec.subject.name()
            ));
        }
        if !snake(&spec.field) {
            return Some(format!("field `{}` is not snake_case", spec.field));
        }
        if RESERVED_FIELDS.contains(&spec.field.as_str()) {
            return Some(format!("field `{}` is reserved", spec.field));
        }
        if spec.description.trim().is_empty() {
            return Some("a description is required".to_owned());
        }
        for (what, block) in self.values() {
            let what = what.map_or("value".to_owned(), |l| format!("languages.{l}.value"));
            if let Some(problem) = block.problem(cel, &what) {
                return Some(problem);
            }
        }
        None
    }
}

impl Deref for Attribute {
    type Target = AttributeSpec;

    fn deref(&self) -> &AttributeSpec {
        &self.0.spec
    }
}

fn kebab(name: &str) -> bool {
    !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

fn snake(name: &str) -> bool {
    !name.is_empty()
        && name.chars().next().is_some_and(|c| c.is_ascii_lowercase())
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        && !name.ends_with('_')
        && !name.contains("__")
}
