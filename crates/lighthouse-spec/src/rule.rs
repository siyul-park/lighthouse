use std::{
    collections::{BTreeMap, BTreeSet},
    ops::Deref,
    sync::Arc,
};

use cel::{
    Program,
    common::ast::{CallExpr, Expr, IdedExpr, LiteralValue},
};
use lighthouse_model::{
    Metadata, Resource, Safety, Severity, Spec, squash,
    ucm::{Applicability, Capability, Requirement, Requirements},
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{
    AttributeUse, Catalog, Check, Env, Error, Example, ExampleKind, Fix, ParamsSchema, Scope,
    SubjectKind, children,
};
use lighthouse_protocol::{RuleRef, hash};

/// A design decision, the way an architecture rule record states one:
/// what was decided and why, its status, and how it is enforced. The engine
/// compiles `check` into the rule that enforces it. A rule without a
/// `check` is documentation only.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleSpec {
    pub title: String,
    /// Why the rule exists: the forces at play, as an architecture
    /// rule record's context states them.
    pub context: String,
    pub scope: Scope,
    /// What the rule demands, in RFC 2119 words.
    pub requirement: String,
    /// Where the rule stands: only an accepted one is enforced.
    #[serde(default, skip_serializing_if = "RuleStatus::is_default")]
    pub status: RuleStatus,
    /// The rules this one replaces, by id. Each becomes `superseded`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub supersedes: Vec<String>,
    /// What follows from the rule, good and bad.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consequences: Option<String>,
    /// The severity of the rule's findings, as authored. `error` is
    /// definitive: it needs no review and only a directive in the code
    /// waives it, and its fix may be safe. `warn` and `info` are review
    /// tasks: a reviewer's judgment may hide them and a fix is at most
    /// unsafe. A rule without a `check` has none. A configuration
    /// `level` changes what is reported and the exit code, never this.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<Severity>,
    /// Whether `<pack>/recommended` holds the rule, as ESLint's
    /// `meta.docs.recommended` says of a rule; `<pack>/strict` holds every
    /// rule. No meaning version depends on it.
    #[serde(default = "yes", skip_serializing_if = "is_yes")]
    pub recommended: bool,
    /// Tunable parameters, as a JSON Schema object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<ParamsSchema>,
    /// The languages the rule applies to, by language id, with what each
    /// changes: param values and the `check` and `fix` that replace the
    /// rule's own. Absent or empty, it applies to every language; otherwise to
    /// exactly these, and `{}` lists a language that changes nothing.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub languages: BTreeMap<String, LanguageSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// How the findings of the rule are fixed; the catalog is the one place
    /// that says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
    /// Where the rule comes from.
    #[serde(default, skip_serializing_if = "Provenance::is_empty")]
    pub provenance: Provenance,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub examples: Vec<Example>,
}

impl Spec for RuleSpec {
    const KIND: &'static str = "Rule";
}

/// Where a rule comes from, in the vocabulary of W3C PROV.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Provenance {
    /// The sources the rule was derived from: a paper, a tool's rule, the
    /// lines of a document it covers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub was_derived_from: Vec<String>,
}

impl Provenance {
    /// Whether nothing is said about where the rule comes from.
    fn is_empty(&self) -> bool {
        self.was_derived_from.is_empty()
    }
}

/// What one language changes about a rule: the values of its params and the
/// `check` and `fix` that replace the rule's own for its files. A block here
/// stands whole in place of the rule's: nothing is taken from the rule's own,
/// and a `check` may be of another `type` (a `fix` may not: see
/// [`LanguageSpec::fix`]).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LanguageSpec {
    /// Values of the rule's params that replace their defaults here.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
    /// How the files of this language are checked, in place of the rule's
    /// `check`. A `cel` or `model` block selects what the rule's
    /// `scope.subject` is about, since the meaning is the rule's. A rule
    /// judged over the project takes only a `command` block here, beside a
    /// `command` check or none of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<Check>,
    /// How the findings in files of this language are fixed, in place of the
    /// rule's `fix`. The fix blocks of a rule are all `cel` or all `command`
    /// (a `model` fix stays the rule's own) and agree on `safety`,
    /// `priority` and `scope`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<Fix>,
}

/// Where a rule stands in its life, as an architecture rule record
/// does. Only an accepted rule is enforced.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum RuleStatus {
    /// Under discussion: written down, not yet enforced.
    Proposed,
    #[default]
    Accepted,
    /// Considered and turned down; kept so the question is not asked again.
    Rejected,
    /// Replaced by another rule (named in that rule's `supersedes`).
    Superseded,
    /// No longer wanted, and nothing replaces it.
    Deprecated,
}

impl RuleStatus {
    /// Whether rules in this state are enforced.
    pub fn enforced(self) -> bool {
        self == Self::Accepted
    }

    /// Whether this is the default, left out of written files.
    pub fn is_default(&self) -> bool {
        *self == Self::Accepted
    }
}

impl std::fmt::Display for RuleStatus {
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

/// One catalog entry: a `Rule` document. `metadata.name` is its
/// `<pack>/<name>` id; the pack file lists it in a section.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Rule(
    Resource<RuleSpec>,
    /// The attributes the rule reads, set when its catalog is sealed.
    #[serde(skip)]
    Arc<AttributeUse>,
);

impl Rule {
    /// A rule with this identity and content.
    pub fn new(metadata: Metadata, spec: RuleSpec) -> Self {
        Self(Resource::new(metadata, spec), Arc::default())
    }

    /// What the check of the rule needs in `language`, and the capabilities
    /// of the natives its blocks read: a provider without them states no
    /// such value. See `RuleSpec::check_requirements`.
    pub fn check_requirements(&self, language: Option<&str>, cel: Option<&Env>) -> Requirements {
        let own = self.0.spec.check_requirements(language, cel);
        self.native_needs(own, language, |uses| match language {
            Some(language) => uses.capabilities_in(language),
            None => uses.capabilities(),
        })
    }

    /// What the fix of the rule needs in `language`, natives included; see
    /// [`Rule::check_requirements`].
    pub fn fix_requirements(&self, language: Option<&str>, cel: Option<&Env>) -> Requirements {
        let own = self.0.spec.fix_requirements(language, cel);
        self.native_needs(own, language, |uses| match language {
            Some(language) => uses.fix_capabilities_in(language),
            None => uses.fix_capabilities(),
        })
    }

    fn native_needs(
        &self,
        own: Requirements,
        language: Option<&str>,
        capabilities: impl for<'a> Fn(&'a AttributeUse) -> &'a [Capability],
    ) -> Requirements {
        let uses = language.map_or(&*self.1, |language| self.1.in_block(language));
        capabilities(uses).iter().fold(own, |needs, capability| {
            needs.with(Requirement::Capability(*capability))
        })
    }

    /// The rule as a model is told about it for the subjects of `language`:
    /// its requirement, what the check of that language asks (its `prompt`,
    /// else the requirement) and the examples of that language as shots. The
    /// empty language is the rule's own check with every example.
    pub fn reference_in(&self, language: &str) -> RuleRef {
        let prompt = self
            .check_in(language)
            .and_then(|check| check.kind.block().prompt().map(str::to_owned));
        self.reference_for(prompt, language)
    }

    /// The rule as a model is told about it when the check of `language` (the
    /// empty one is the rule's own) asks `prompt`: the examples are the ones
    /// of that language.
    pub fn reference_for(&self, prompt: Option<String>, language: &str) -> RuleRef {
        let shots = |kind: ExampleKind| -> Vec<lighthouse_protocol::Example> {
            self.examples
                .iter()
                .filter(|example| example.kind == kind)
                .filter(|example| language.is_empty() || example.language == language)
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
        RuleRef {
            id: self.id().to_owned(),
            requirement: self.requirement.clone(),
            prompt: prompt.unwrap_or_else(|| self.requirement.clone()),
            valid: shots(ExampleKind::Valid),
            invalid: shots(ExampleKind::Invalid),
        }
    }

    /// What a model is told of the rule by the language of the subject: the
    /// reference of each language the rule has a block or an example for, and
    /// under the empty language the rule's own, which any other language gets.
    pub fn references(&self) -> BTreeMap<String, RuleRef> {
        let languages: BTreeSet<&str> = self
            .languages
            .keys()
            .map(String::as_str)
            .chain(
                self.examples
                    .iter()
                    .map(|example| example.language.as_str()),
            )
            .chain(std::iter::once(""))
            .collect();
        languages
            .into_iter()
            .map(|language| (language.to_owned(), self.reference_in(language)))
            .collect()
    }

    /// Whether this is a rule of the bundled catalog as it ships: the
    /// programs it names are Lighthouse's own.
    pub fn bundled(&self, shipped: &Catalog) -> bool {
        shipped
            .rule(self.id())
            .is_some_and(|shipped| shipped == self)
    }

    /// The `<pack>/<name>` id.
    pub fn id(&self) -> &str {
        &self.0.metadata.name
    }

    /// The identity that outlives the id: a UUID v4 assigned once. `None` for
    /// a rule that was written without one.
    pub fn uid(&self) -> Option<&str> {
        self.0.metadata.uid.as_deref()
    }

    /// How the judgment log names the rule: its uid, else its id.
    pub fn key(&self) -> &str {
        self.uid().unwrap_or_else(|| self.id())
    }

    /// Whether `key` names the rule: its uid or its id.
    pub fn is_key(&self, key: &str) -> bool {
        self.uid() == Some(key) || self.id() == key
    }

    /// The identity and labels of the rule.
    pub fn metadata(&self) -> &Metadata {
        &self.0.metadata
    }

    /// What the rule says.
    pub fn spec(&self) -> &RuleSpec {
        &self.0.spec
    }

    /// The pack the rule belongs to: the prefix of its id.
    pub fn pack(&self) -> &str {
        self.id().split_once('/').map_or("", |(pack, _)| pack)
    }

    /// The name inside the pack: the id without its pack.
    pub fn short_name(&self) -> &str {
        self.id()
            .split_once('/')
            .map_or(self.id(), |(_, name)| name)
    }

    /// The same rule changed by `change`.
    pub fn map_spec(self, change: impl FnOnce(RuleSpec) -> RuleSpec) -> Self {
        let Resource { metadata, spec } = self.0;
        Self(Resource::new(metadata, change(spec)), self.1)
    }

    /// Identifies this wording of the rule: the hash of its definition.
    pub fn version(&self) -> String {
        let text = serde_json::to_string(&json!({ "name": self.id(), "spec": self.spec() }))
            .expect("a rule serializes");
        hash::short(&text, 8)
    }

    /// Whether the rule applies to code in `language`: it lists no
    /// language, or lists this one.
    pub fn applies_to(&self, language: &str) -> bool {
        self.languages.is_empty() || self.languages.contains_key(language)
    }

    /// What the rule's subjects may be: its scope's code, in the languages
    /// it applies to.
    pub fn applicability(&self) -> Applicability {
        self.scope
            .applicability()
            .only(self.languages.keys().cloned())
    }

    /// Defaults filled in and configured keys checked against the declared
    /// params; `language` selects its param values over the defaults.
    pub fn resolve_params(
        &self,
        configured: &Map<String, Value>,
        language: Option<&str>,
    ) -> Result<Map<String, Value>, Error> {
        let spec = self.spec();
        let empty = ParamsSchema::default();
        let schema = spec.params.as_ref().unwrap_or(&empty);
        let own = language
            .and_then(|l| spec.languages.get(l))
            .map(|l| &l.params);
        crate::params::resolve(self.id(), schema, own, configured)
    }

    /// Identifies what the rule means: the hash of its requirement,
    /// severity, scope and params (types and defaults, with the values each
    /// language sets). A judgment stays valid exactly while this does not
    /// change. How the rule is checked is not part of it, so a rule
    /// may move from review to a rule, or from one provider to another, and
    /// keep its judgments. Wording, examples, param descriptions, the
    /// ADR fields, the envelope and the file format do not change it either.
    pub fn meaning_version(&self) -> String {
        hash::short(&self.meaning_content().to_string(), 8)
    }

    /// Identifies how the rule is checked in `language`: the hash of the
    /// effective `check` and `fix` there and, of the attributes it reads, the
    /// blocks that compute them there (every block when there is no language).
    /// It is recorded with findings for evaluation and never expires a
    /// judgment.
    pub fn check_revision(&self, language: Option<&str>) -> String {
        let attributes = match language {
            Some(language) => self.1.in_block(language).revision_in(language),
            None => self.1.revision(),
        };
        let natives = match language {
            Some(language) => self.1.in_block(language).natives(),
            None => self.1.natives(),
        };
        let (check, fix) = match language {
            Some(language) => (self.check_in(language), self.fix_in(language)),
            None => (self.check.as_ref(), self.fix.as_ref()),
        };
        // Without a language, the blocks of every language are part of it.
        let given: BTreeMap<&String, Value> = match language {
            Some(_) => BTreeMap::new(),
            None => self
                .languages
                .iter()
                .filter(|(_, l)| l.check.is_some() || l.fix.is_some())
                .map(|(id, l)| (id, json!({ "check": l.check, "fix": l.fix })))
                .collect(),
        };
        let mut content = json!({ "check": check, "fix": fix });
        if !given.is_empty() {
            content["languages"] = json!(given);
        }
        if let Some(attributes) = attributes {
            content["attributes"] = attributes.clone();
        }
        if !natives.is_empty() {
            content["natives"] = json!(natives);
        }
        hash::short(&content.to_string(), 8)
    }

    /// The CEL check that judges the files of `language`: the effective
    /// check's own, or the one a model check stands on.
    pub fn cel_check_in(&self, language: &str) -> Option<std::borrow::Cow<'_, crate::CelCheck>> {
        self.cel_of(self.check_in(language)?)
    }

    /// The CEL check of the rule's own `check`, which the languages that give
    /// none are judged by: its own, or the one a model check stands on.
    pub fn own_cel_check(&self) -> Option<std::borrow::Cow<'_, crate::CelCheck>> {
        self.cel_of(self.check.as_ref()?)
    }

    pub(crate) fn cel_of<'a>(
        &self,
        check: &'a Check,
    ) -> Option<std::borrow::Cow<'a, crate::CelCheck>> {
        check.kind.block().as_cel(self.scope.subject)
    }

    /// The attributes the rule reads, directly or through others.
    pub fn attribute_use(&self) -> &AttributeUse {
        &self.1
    }

    /// Records which attributes the rule reads: set once its catalog is
    /// sealed.
    pub(crate) fn with_attribute_use(mut self, uses: AttributeUse) -> Self {
        self.set_attribute_use(uses);
        self
    }

    pub(crate) fn set_attribute_use(&mut self, uses: AttributeUse) {
        self.1 = Arc::new(uses);
    }

    /// The scope as the meaning hashes it: a `reference` subject keeps the
    /// spelling `edge` it had, as `options` stays the hashed name of `params`,
    /// so that renaming it moves no version.
    fn scope_content(&self) -> Value {
        let mut scope = json!(self.scope);
        if self.scope.subject == SubjectKind::Reference {
            scope["subject"] = json!("edge");
        }
        scope
    }

    fn meaning_content(&self) -> Value {
        let mut content = json!({
            "requirement": squash(&self.requirement),
            "severity": self.severity,
            "scope": self.scope_content(),
            "options": crate::params::content(
                self.params.as_ref(),
                self.languages.iter().map(|(id, l)| (id, &l.params)),
            ),
        });
        if let Some(attributes) = self.1.meaning() {
            content["attributes"] = attributes.clone();
        }
        content
    }

    pub(crate) fn into_resource(self) -> Resource<RuleSpec> {
        self.0
    }
}

impl Deref for Rule {
    type Target = RuleSpec;

    fn deref(&self) -> &RuleSpec {
        &self.0.spec
    }
}

/// Rules are the same when they say the same: what a catalog works out of
/// them (the attributes they read) is not part of it.
impl PartialEq for Rule {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl RuleSpec {
    /// How the files of `language` are checked: the block the language gives,
    /// which replaces the rule's `check` whole, else the rule's own.
    pub fn check_in(&self, language: &str) -> Option<&Check> {
        self.languages
            .get(language)
            .and_then(|l| l.check.as_ref())
            .or(self.check.as_ref())
    }

    /// How the findings in files of `language` are fixed: the block the
    /// language gives, which replaces the rule's `fix` whole, else the rule's
    /// own.
    pub fn fix_in(&self, language: &str) -> Option<&Fix> {
        self.languages
            .get(language)
            .and_then(|l| l.fix.as_ref())
            .or(self.fix.as_ref())
    }

    /// Every `check` block of the rule: its own, then the languages'.
    pub fn checks(&self) -> impl Iterator<Item = &Check> {
        self.check
            .iter()
            .chain(self.languages.values().filter_map(|l| l.check.as_ref()))
    }

    /// Every `fix` block of the rule: its own, then the languages'.
    pub fn fixes(&self) -> impl Iterator<Item = &Fix> {
        self.fix
            .iter()
            .chain(self.languages.values().filter_map(|l| l.fix.as_ref()))
    }

    /// The block that stands for the rule's check where one is told of the
    /// rule as a whole: its own, else the first a language gives.
    pub fn primary_check(&self) -> Option<&Check> {
        self.checks().next()
    }

    /// The block that stands for the rule's fix where one is told of the rule
    /// as a whole: its own, else the first a language gives. The blocks of a
    /// rule agree on `safety`, `priority` and `scope`, so any of them says.
    pub fn primary_fix(&self) -> Option<&Fix> {
        self.fixes().next()
    }

    /// Whether any language, or the rule, has a check.
    pub fn has_check(&self) -> bool {
        self.checks().next().is_some()
    }

    /// The widest safety a fix of this rule can have, whoever makes the
    /// fix: the one place that says. A fix is `safe` only when a program makes
    /// it and the rule authors `error`, and then as far as its `safety`
    /// allows; every other fix, a model's among them, is `unsafe`. A
    /// provider's claim can make it `unsafe`, never `safe` again. The
    /// project's `[spec.rules."<id>"] safety` replaces all of that in the fix plan.
    pub fn fix_safety(&self) -> Safety {
        match self.primary_fix() {
            Some(fix) if fix.deterministic() && self.severity == Some(Severity::Error) => {
                fix.safety
            }
            _ => Safety::Unsafe,
        }
    }

    /// Whether a program decides the rule's findings, as opposed to agent
    /// review (`judged`) or nothing (documentation).
    pub fn automated(&self) -> bool {
        self.has_check() && self.checks().all(|c| c.kind.deterministic())
    }

    /// Whether the rule orders declarations: a program settles every subject
    /// of each of its checks, and its fixes move or reorder within a file.
    pub fn orders(&self, cel: &Env) -> bool {
        let edits: Vec<Program> = self
            .fixes()
            .filter_map(|fix| cel.compile(fix.kind.block().sources().first()?).ok())
            .collect();
        let moves_to_a_file_edge = |call: &CallExpr| {
            call.func_name == "move"
                && call.args.get(1).is_some_and(|anchor| {
                    matches!(&anchor.expr, Expr::Call(a) if matches!(a.func_name.as_str(), "start" | "end"))
                })
        };
        let reorders = |call: &CallExpr| matches!(call.func_name.as_str(), "move" | "reorder");
        self.has_check()
            && self
                .checks()
                .all(|check| settles(cel, check, self.scope.subject))
            && edits.iter().any(|p| calls(p.expression(), &reorders))
            && !edits
                .iter()
                .any(|p| calls(p.expression(), &moves_to_a_file_edge))
    }

    /// Whether a model decides some of what the rule finds: a check of it
    /// is a model's, or leaves subjects to one (`abstain`).
    pub fn model_decides(&self) -> bool {
        self.asks_model()
            || self.checks().any(|check| {
                let cel = check.kind.block().as_cel(self.scope.subject);
                cel.is_some_and(|cel| cel.abstain.is_some())
            })
    }

    /// Whether the rule is enforced: accepted, and it has a check.
    pub fn enforced(&self) -> bool {
        self.status.enforced() && self.has_check()
    }
}

/// The severity a finding's rule authored, else the severity the finding
/// has: what decides whether a judgment may hide it and a fix may be safe.
pub fn authored_severity(severity: Severity, rule: Option<&Rule>) -> Severity {
    rule.and_then(|d| d.severity).unwrap_or(severity)
}

fn yes() -> bool {
    true
}

fn is_yes(value: &bool) -> bool {
    *value
}

/// Whether `check` alone decides what a rule about `subject` finds: a `cel`
/// check that selects, leaves nothing to a model and can hold.
fn settles(env: &Env, check: &Check, subject: SubjectKind) -> bool {
    let block = check.kind.block();
    block.deterministic()
        && block.as_cel(subject).is_some_and(|cel| {
            cel.selects(subject).is_some() && cel.abstain.is_none() && !never(env, &cel.condition)
        })
}

/// Whether `condition` is the literal `false`.
fn never(env: &Env, condition: &str) -> bool {
    env.compile(condition).is_ok_and(|program| {
        matches!(&program.expression().expr,
            Expr::Literal(LiteralValue::Boolean(b)) if !*b.inner())
    })
}

/// Whether `expr` holds a call that `found` accepts.
fn calls(expr: &IdedExpr, found: &dyn Fn(&CallExpr) -> bool) -> bool {
    matches!(&expr.expr, Expr::Call(call) if found(call))
        || children(expr).into_iter().any(|child| calls(child, found))
}
