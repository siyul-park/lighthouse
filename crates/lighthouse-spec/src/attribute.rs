//! The `Attribute` kind: a named value derived from native attributes (and other
//! attributes) for each node of one subject kind, read like a native attribute.

use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Deref,
};

use lighthouse_model::{Metadata, Resource, Spec};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    AttributeRef, Error, FieldRead, OBJECT, OptionsSchema, PARAMS, REQUEST, Select, VARIABLES,
    Variable,
};

/// The names an attribute's field may not take: the roots of an expression.
/// What a node has already is a native, which no attribute may share a field
/// with.
pub(crate) const RESERVED_FIELDS: [&str; 4] = [OBJECT, PARAMS, VARIABLES, REQUEST];

pub use lighthouse_model::AttributeParams;

/// The spec of the `Attribute` kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributeSpec {
    /// The kind of node the attribute is a field of.
    pub subject: AttributeSubject,
    /// The name nodes of the subject read it by: snake_case, and no field of
    /// the node or of its ancestors kinds.
    #[schemars(regex(pattern = crate::name::SNAKE_CASE))]
    pub field: String,
    pub description: String,
    /// What a project may tune, as a rule's `params`.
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
    /// Not supported yet.
    Comment,
    /// Not supported yet.
    Directive,
    /// Not supported yet.
    Module,
    /// Not supported yet.
    Project,
    /// Not supported yet.
    Reference,
    /// Not supported yet.
    Event,
    /// Not supported yet.
    Rule,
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
            Self::Reference => "reference",
            Self::Event => "event",
            Self::Rule => "rule",
        }
    }

    /// The subject spelled `name`, as `name` gives it.
    pub fn from_name(name: &str) -> Option<Self> {
        [
            Self::File,
            Self::Symbol,
            Self::Function,
            Self::Test,
            Self::Comment,
            Self::Directive,
            Self::Module,
            Self::Project,
            Self::Reference,
            Self::Event,
            Self::Rule,
        ]
        .into_iter()
        .find(|subject| subject.name() == name)
    }

    /// The subject whose nodes a check that selects `select` judges, when
    /// attributes can be a field of them.
    pub fn of(select: Select) -> Option<Self> {
        match select {
            Select::Symbol => Some(Self::Symbol),
            Select::Function => Some(Self::Function),
            Select::Test => Some(Self::Test),
            Select::File => Some(Self::File),
            Select::Comment => Some(Self::Comment),
            Select::Directive => Some(Self::Directive),
            Select::Reference | Select::Module | Select::Event | Select::Rule => None,
        }
    }

    /// The subject of the nodes a check that selects `select` judges.
    pub fn node_of(select: Select) -> Self {
        match select {
            Select::Symbol => Self::Symbol,
            Select::Function => Self::Function,
            Select::Test => Self::Test,
            Select::File => Self::File,
            Select::Comment => Self::Comment,
            Select::Directive => Self::Directive,
            Select::Reference => Self::Reference,
            Select::Module => Self::Module,
            Select::Event => Self::Event,
            Select::Rule => Self::Rule,
        }
    }

    /// The sort of the attributes of its nodes when they are symbols: `symbol`,
    /// `function` or `test`.
    pub fn sort(self) -> Option<&'static str> {
        match self {
            Self::Symbol | Self::Function | Self::Test => Some(self.name()),
            Self::File
            | Self::Comment
            | Self::Directive
            | Self::Module
            | Self::Project
            | Self::Reference
            | Self::Event
            | Self::Rule => None,
        }
    }

    /// Whether attributes of this subject are supported: the file and the
    /// symbols of one file, which attributes are built for.
    pub fn supported(self) -> bool {
        self == Self::File || self.sort().is_some()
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
}

/// One `Attribute` document. `metadata.name` is its `<pack>/<name>` id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Attribute {
    resource: Resource<AttributeSpec>,
    /// The fields the expressions of each block read of nodes, by the language
    /// the block is for (`""`: the attribute's own), set when it is loaded.
    #[serde(skip)]
    reads: BTreeMap<String, Vec<FieldRead>>,
    /// The attributes each block reads directly, set when its catalog is
    /// sealed.
    #[serde(skip)]
    refs: BTreeMap<String, Vec<AttributeRef>>,
}

impl Attribute {
    /// An attribute with this identity and content.
    pub(crate) fn new(metadata: Metadata, spec: AttributeSpec) -> Self {
        Self {
            resource: Resource::new(metadata, spec),
            reads: BTreeMap::new(),
            refs: BTreeMap::new(),
        }
    }

    /// The `<pack>/<name>` id.
    pub fn id(&self) -> &str {
        &self.resource.metadata.name
    }

    /// The pack the attribute belongs to: the prefix of its id.
    pub fn pack(&self) -> &str {
        self.id().split_once('/').map_or("", |(pack, _)| pack)
    }

    /// The same attribute with what each of its blocks reads of nodes.
    pub(crate) fn with_reads(mut self, reads: BTreeMap<String, Vec<FieldRead>>) -> Self {
        self.reads = reads;
        self
    }

    /// What each block reads of nodes, by the language it is for.
    pub(crate) fn read_fields(&self) -> impl Iterator<Item = (&str, &[FieldRead])> {
        self.reads
            .iter()
            .map(|(l, reads)| (l.as_str(), reads.as_slice()))
    }

    /// Records the attributes each block reads directly.
    pub(crate) fn set_refs(&mut self, refs: BTreeMap<String, Vec<AttributeRef>>) {
        self.refs = refs;
    }

    /// The attributes the block that computes the attribute in `language`
    /// reads directly, with their fields and subjects.
    pub fn refs_in(&self, language: &str) -> &[AttributeRef] {
        self.refs
            .get(self.block_in(language))
            .map_or(&[], Vec::as_slice)
    }

    /// The attributes any block reads directly, by id.
    pub(crate) fn linked(&self) -> BTreeSet<&str> {
        self.refs
            .values()
            .flatten()
            .map(|r| r.id.as_str())
            .collect()
    }

    /// The languages that have a block of their own, and `""` for the
    /// attribute's.
    pub fn blocks(&self) -> BTreeSet<&str> {
        self.values()
            .map(|(language, _)| language.unwrap_or(""))
            .collect()
    }

    /// The language whose block computes the attribute in `language`: its own
    /// when it has one, else `""`.
    pub(crate) fn block_in(&self, language: &str) -> &str {
        match self.languages.get_key_value(language) {
            Some((own, l)) if l.value.is_some() => own,
            _ => "",
        }
    }

    /// What the attribute says.
    pub fn spec(&self) -> &AttributeSpec {
        &self.resource.spec
    }

    /// Every computing block: the attribute's own and the languages'.
    pub(crate) fn values(&self) -> impl Iterator<Item = (Option<&str>, &AttributeValue)> {
        self.value.iter().map(|v| (None, v)).chain(
            self.languages
                .iter()
                .filter_map(|(id, l)| l.value.as_ref().map(|v| (Some(id.as_str()), v))),
        )
    }

    /// The block that computes the attribute in `language`: the language's own,
    /// else the default; none where it has no value, and what reads it is not
    /// applicable.
    pub fn value_in(&self, language: &str) -> Option<&AttributeValue> {
        match self.block_in(language) {
            "" => self.value.as_ref(),
            own => self.languages[own].value.as_ref(),
        }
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
    /// what a project configures, and never how the value is computed. `None`
    /// for an attribute without params: a value the code model could state
    /// as well changes nothing a judgment was about.
    pub(crate) fn meaning_content(&self) -> Option<Value> {
        let params = crate::options::content(
            self.params.as_ref(),
            self.languages.iter().map(|(id, l)| (id, &l.params)),
        );
        let empty = |key: &str| params[key].as_object().is_none_or(Map::is_empty);
        if empty("properties") && empty("languages") {
            return None;
        }
        Some(json!({
            "subject": self.subject,
            "field": self.field,
            "params": params,
        }))
    }

    /// What the value in `language` depends on besides the code: what the
    /// attribute means (subject, field, params) and the block that computes it
    /// there.
    pub fn revision_in(&self, language: &str) -> Value {
        json!({
            "meaning": self.meaning_content().unwrap_or(Value::Null),
            "value": self.value_in(language),
        })
    }

    /// How the value is computed, in every language.
    pub(crate) fn revision_content(&self) -> Value {
        json!({ "value": self.value, "languages": self.languages.iter()
            .filter_map(|(id, l)| l.value.as_ref().map(|v| (id.clone(), v)))
            .collect::<BTreeMap<_, _>>() })
    }
}

impl Deref for Attribute {
    type Target = AttributeSpec;

    fn deref(&self) -> &AttributeSpec {
        &self.resource.spec
    }
}
