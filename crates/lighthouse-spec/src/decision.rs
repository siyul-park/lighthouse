use std::{collections::BTreeMap, ops::Deref, sync::Arc};

use lighthouse_model::{Metadata, Resource, Safety, Severity, Spec, squash, ucm::Applicability};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    AttributeUse, Catalog, Check, CheckKind, Error, Example, ExampleKind, Fix, OptionsSchema,
    Program, Scope,
};
use lighthouse_protocol::{DecisionRef, hash};

/// A design decision, the way an architecture decision record states one:
/// what was decided and why, its status, and how it is enforced. The engine
/// compiles `check` into the rule that enforces it. A decision without a
/// `check` is documentation only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecisionSpec {
    pub title: String,
    /// Why the decision exists: the forces at play, as an architecture
    /// decision record's context states them.
    pub context: String,
    pub scope: Scope,
    /// What the decision demands, in RFC 2119 words.
    pub requirement: String,
    /// Where the decision stands: only an accepted one is enforced.
    #[serde(default, skip_serializing_if = "DecisionStatus::is_default")]
    pub status: DecisionStatus,
    /// The decisions this one replaces, by id. Each becomes `superseded`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
    /// What follows from the decision, good and bad.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consequences: Option<String>,
    /// The severity of the decision's findings, as authored. `error` is
    /// definitive: it needs no review and only a directive in the code
    /// waives it, and its fix may be safe. `warn` and `info` are review
    /// tasks: a reviewer's judgment may hide them and a fix is at most
    /// unsafe. A decision without a `check` has none. A configuration
    /// `level` changes what is reported and the exit code, never this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
    /// Tunable parameters, as a JSON Schema object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<OptionsSchema>,
    /// The languages the decision applies to, by language id, with what each
    /// changes: option values and the programs of a command. Absent or empty,
    /// it applies to every language; otherwise to exactly these, and `{}` lists
    /// a language that changes nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub languages: BTreeMap<String, LanguageSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// How the findings of the rule are fixed; the catalog is the one place
    /// that says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
    /// Where the decision comes from.
    #[serde(default, skip_serializing_if = "Provenance::is_empty")]
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
}

impl Spec for DecisionSpec {
    const KIND: &'static str = "Decision";
}

/// Where a decision comes from, in the vocabulary of W3C PROV.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Provenance {
    /// The sources the decision was derived from: a paper, a tool's rule, the
    /// lines of a document it covers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub was_derived_from: Vec<String>,
}

impl Provenance {
    /// Whether nothing is said about where the decision comes from.
    pub fn is_empty(&self) -> bool {
        self.was_derived_from.is_empty()
    }
}

/// What one language changes about a decision: the values of its params and
/// the programs that check and fix its files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LanguageSpec {
    /// Values of the decision's params that replace their defaults here.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
    /// The program that checks the files of this language, in place of the
    /// decision's own `command` check, which it needs to be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Program>,
    /// The program that fixes the findings in files of this language, in
    /// place of the decision's own `command` fix, which it needs to be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Program>,
}

/// Where a decision stands in its life, as an architecture decision record
/// does. Only an accepted decision is enforced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum DecisionStatus {
    /// Under discussion: written down, not yet enforced.
    Proposed,
    #[default]
    Accepted,
    /// Considered and turned down; kept so the question is not asked again.
    Rejected,
    /// Replaced by another decision (named in that decision's `supersedes`).
    Superseded,
    /// No longer wanted, and nothing replaces it.
    Deprecated,
}

impl DecisionStatus {
    /// Whether decisions in this state are enforced.
    pub fn enforced(self) -> bool {
        self == Self::Accepted
    }

    /// Whether this is the default, left out of written files.
    pub fn is_default(&self) -> bool {
        *self == Self::Accepted
    }
}

impl std::fmt::Display for DecisionStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Proposed => "proposed",
            Self::Accepted => "accepted",
            Self::Rejected => "rejected",
            Self::Superseded => "superseded",
            Self::Deprecated => "deprecated",
        })
    }
}

/// One catalog entry: a `Decision` document. `metadata.name` is its
/// `<pack>/<name>` id; the pack file lists it in a section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Decision(
    Resource<DecisionSpec>,
    /// The attributes the decision reads, set when its catalog is sealed.
    #[serde(skip)]
    Arc<AttributeUse>,
);

impl Decision {
    /// A decision with this identity and content.
    pub fn new(metadata: Metadata, spec: DecisionSpec) -> Self {
        Self(Resource::new(metadata, spec), Arc::default())
    }

    /// The decision as a model is told about it: its requirement, what the check
    /// asks (the `prompt`, else the requirement) and its examples as shots.
    pub fn reference(&self) -> DecisionRef {
        let prompt = self.check.as_ref().and_then(|check| match &check.kind {
            CheckKind::Cel(cel) => cel.prompt.clone(),
            CheckKind::Model(model) => model.prompt.clone(),
            _ => None,
        });
        let shots = |kind: ExampleKind| -> Vec<lighthouse_protocol::Example> {
            self.examples
                .iter()
                .filter(|example| example.kind == kind)
                .map(|example| lighthouse_protocol::Example {
                    language: example.language.clone(),
                    code: example
                        .files
                        .iter()
                        .map(|f| format!("// {}\n{}", f.path, f.text()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                    note: example.name.clone(),
                })
                .collect()
        };
        DecisionRef {
            id: self.id().to_owned(),
            requirement: self.requirement.clone(),
            prompt: prompt.unwrap_or_else(|| self.requirement.clone()),
            valid: shots(ExampleKind::Valid),
            invalid: shots(ExampleKind::Invalid),
        }
    }

    /// Whether this is a decision of the bundled catalog as it ships: the
    /// programs it names are Lighthouse's own.
    pub fn bundled(&self, shipped: &Catalog) -> bool {
        shipped
            .decision(self.id())
            .is_some_and(|shipped| shipped == self)
    }

    /// The `<pack>/<name>` id.
    pub fn id(&self) -> &str {
        &self.0.metadata.name
    }

    /// The identity that outlives the id: a UUID v4 assigned once. `None` for
    /// a decision that was written without one.
    pub fn uid(&self) -> Option<&str> {
        self.0.metadata.uid.as_deref()
    }

    /// How the decision log names the decision: its uid, else its id.
    pub fn key(&self) -> &str {
        self.uid().unwrap_or_else(|| self.id())
    }

    /// Whether `key` names the decision: its uid or its id.
    pub fn is_key(&self, key: &str) -> bool {
        self.uid() == Some(key) || self.id() == key
    }

    /// The same decision with this uid.
    pub fn with_uid(mut self, uid: impl Into<String>) -> Self {
        self.0.metadata.uid = Some(uid.into());
        self
    }

    /// The identity and labels of the decision.
    pub fn metadata(&self) -> &Metadata {
        &self.0.metadata
    }

    /// What the decision says.
    pub fn spec(&self) -> &DecisionSpec {
        &self.0.spec
    }

    /// The pack the decision belongs to: the prefix of its id.
    pub fn pack(&self) -> &str {
        self.id().split_once('/').map_or("", |(pack, _)| pack)
    }

    /// The name inside the pack: the id without its pack.
    pub fn short_name(&self) -> &str {
        self.id()
            .split_once('/')
            .map_or(self.id(), |(_, name)| name)
    }

    /// The same decision changed by `change`.
    pub fn map_spec(self, change: impl FnOnce(DecisionSpec) -> DecisionSpec) -> Self {
        let Resource { metadata, spec } = self.0;
        Self(Resource::new(metadata, change(spec)), self.1)
    }

    /// Identifies this wording of the decision: the hash of its definition.
    pub fn version(&self) -> String {
        let text = serde_json::to_string(&json!({ "name": self.id(), "spec": self.spec() }))
            .expect("a decision serializes");
        hash::short(&text, 8)
    }

    /// Whether the decision applies to code in `language`: it lists no
    /// language, or lists this one.
    pub fn applies_to(&self, language: &str) -> bool {
        self.languages.is_empty() || self.languages.contains_key(language)
    }

    /// What the decision's subjects may be: its scope's code, in the languages
    /// it applies to.
    pub fn applicability(&self) -> Applicability {
        self.scope
            .applicability()
            .only(self.languages.keys().cloned())
    }

    /// The id of the decision whose options this one reads (`params.from`).
    pub fn options_from(&self) -> Option<&str> {
        self.params.as_ref()?.from.as_deref()
    }

    /// The same decision over the options of `source`: the options `source`
    /// declares and this does not, with their defaults and the values the
    /// languages of `source` set, are this decision's too, and listed in
    /// `options.inherited`; the languages it applies to stay its own.
    #[must_use]
    pub fn inheriting(&self, source: &Decision) -> Self {
        let mut spec = self.spec().clone();
        let schema = spec.params.get_or_insert_with(OptionsSchema::default);
        let own: Vec<String> = schema.properties.keys().cloned().collect();
        if let Some(from) = &source.params {
            for (key, property) in &from.properties {
                if !own.contains(key) {
                    schema.properties.insert(key.clone(), property.clone());
                    schema.inherited.push(key.clone());
                }
            }
        }
        for (language, source_language) in &source.languages {
            for (key, value) in &source_language.params {
                if schema.inherited.contains(key) {
                    schema
                        .inherited_languages
                        .entry(language.clone())
                        .or_default()
                        .insert(key.clone(), value.clone());
                }
            }
        }
        Self(Resource::new(self.metadata().clone(), spec), self.1.clone())
    }

    /// This decision, configured with `options`, as the others it runs with
    /// see it: when it reads the options of one of them (`params.from`) it is
    /// [`inheriting`](Self::inheriting) it, and has the values that decision
    /// is configured with for the options it inherits. What the decision does
    /// is keyed by all of that.
    #[must_use]
    pub fn seen_among(
        &self,
        options: &Map<String, Value>,
        others: &[(&Decision, &Map<String, Value>)],
    ) -> (Self, Map<String, Value>) {
        let source = self
            .options_from()
            .and_then(|from| others.iter().find(|(other, _)| other.id() == from));
        let Some(&(source, given)) = source else {
            return (self.clone(), options.clone());
        };
        let view = self.inheriting(source);
        let mut all = options.clone();
        let inherited = view.params.iter().flat_map(|o| o.inherited.iter());
        for key in inherited {
            if let Some(value) = given.get(key) {
                all.insert(key.clone(), value.clone());
            }
        }
        (view, all)
    }

    /// Defaults filled in and configured keys checked against the declared
    /// options; `language` selects its option values over the defaults.
    pub fn resolve_options(
        &self,
        configured: &Map<String, Value>,
        language: Option<&str>,
    ) -> Result<Map<String, Value>, Error> {
        let spec = self.spec();
        let empty = OptionsSchema::default();
        let schema = spec.params.as_ref().unwrap_or(&empty);
        let own = language
            .and_then(|l| spec.languages.get(l))
            .map(|l| &l.params);
        let inherited = language.and_then(|l| schema.inherited_languages.get(l));
        crate::options::resolve(self.id(), schema, [own, inherited], configured)
    }

    /// Identifies what the decision means: the hash of its requirement,
    /// severity, scope and options (types and defaults, with the values each
    /// language sets). A judgment stays valid exactly while this does not
    /// change. How the decision is checked is not part of it, so a decision
    /// may move from review to a rule, or from one provider to another, and
    /// keep its judgments. Wording, examples, option descriptions, the
    /// ADR fields, the envelope and the file format do not change it either.
    pub fn meaning_version(&self) -> String {
        hash::short(&self.meaning_content().to_string(), 8)
    }

    /// Identifies how the decision is checked: the hash of its `check`. It is
    /// recorded with findings for evaluation and never expires a judgment.
    pub fn check_revision(&self) -> String {
        match self.1.revision() {
            None => hash::short(&json!(self.check).to_string(), 8),
            Some(attributes) => hash::short(
                &json!({ "check": self.check, "attributes": attributes }).to_string(),
                8,
            ),
        }
    }

    /// The attributes the decision reads, directly or through others.
    pub fn attribute_use(&self) -> &AttributeUse {
        &self.1
    }

    /// Records which attributes the decision reads: set once its catalog is
    /// sealed.
    pub(crate) fn with_attribute_use(mut self, uses: AttributeUse) -> Self {
        self.set_attribute_use(uses);
        self
    }

    pub(crate) fn set_attribute_use(&mut self, uses: AttributeUse) {
        self.1 = Arc::new(uses);
    }

    fn meaning_content(&self) -> Value {
        let mut content = json!({
            "requirement": squash(&self.requirement),
            "severity": self.severity,
            "scope": self.scope,
            "options": self.options_content(),
        });
        if let Some(attributes) = self.1.meaning() {
            content["attributes"] = attributes.clone();
        }
        content
    }

    /// The option types and defaults, and the values each language sets.
    fn options_content(&self) -> Value {
        let empty = OptionsSchema::default();
        let schema = self.params.as_ref().unwrap_or(&empty);
        let properties: Map<String, Value> = schema
            .properties
            .iter()
            .map(|(name, p)| (name.clone(), option_content(p)))
            .collect();
        let languages: Map<String, Value> = self
            .languages
            .iter()
            .filter(|(_, l)| !l.params.is_empty())
            .map(|(id, l)| (id.clone(), Value::Object(l.params.clone())))
            .collect();
        json!({ "properties": properties, "languages": languages })
    }

    pub(crate) fn into_resource(self) -> Resource<DecisionSpec> {
        self.0
    }
}

impl Deref for Decision {
    type Target = DecisionSpec;

    fn deref(&self) -> &DecisionSpec {
        &self.0.spec
    }
}

/// Decisions are the same when they say the same: what a catalog works out of
/// them (the attributes they read) is not part of it.
impl PartialEq for Decision {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl DecisionSpec {
    /// The widest safety a fix of this decision can have, whoever makes the
    /// fix: the one place that says. A fix is `safe` only when a program makes
    /// it and the decision authors `error`, and then as far as its `safety`
    /// allows; every other fix, a model's among them, is `unsafe`. A
    /// provider's claim can make it `unsafe`, never `safe` again. The
    /// `configured` safety of the project (`[rules."<id>"] safety`) is
    /// applied last and replaces all of that, as ruff's `extend-safe-fixes`
    /// does.
    pub fn fix_safety(&self, configured: Option<Safety>) -> Safety {
        configured.unwrap_or_else(|| match &self.fix {
            Some(fix) if fix.deterministic() && self.severity == Some(Severity::Error) => {
                fix.safety
            }
            _ => Safety::Unsafe,
        })
    }

    /// Whether a program decides the decision's findings, as opposed to agent
    /// review (`judged`) or nothing (documentation).
    pub fn automated(&self) -> bool {
        self.check.as_ref().is_some_and(|c| c.kind.deterministic())
    }

    /// Whether the decision is enforced: accepted, and it has a check.
    pub fn enforced(&self) -> bool {
        self.status.enforced() && self.check.is_some()
    }
}

/// The severity a finding's decision authored, else the severity the finding
/// has: what decides whether a judgment may hide it and a fix may be safe.
pub fn authored_severity(severity: Severity, decision: Option<&Decision>) -> Severity {
    decision.and_then(|d| d.severity).unwrap_or(severity)
}

/// What an option contributes to the meaning: its type and default, and the
/// alternatives or named shape a plain type does not say.
pub(crate) fn option_content(property: &crate::OptionSchema) -> Value {
    let mut content = json!({ "type": property.kind, "default": property.default });
    if !property.one_of.is_empty() || property.reference.is_some() {
        content["shape"] = json!(property.shape);
    }
    content
}
