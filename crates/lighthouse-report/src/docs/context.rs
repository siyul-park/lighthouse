//! What a docs template reads: the catalog of the packs asked for, as plain
//! data. Every key is always present, an absent value is `null` or an empty
//! list, and there are no maps, so a template never depends on the data for
//! which keys exist.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_model::{Params, Spec};
use lighthouse_spec::{Attribute, Catalog, ParamsSchema, Rule};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Map, Value};

use super::{
    DOCS_URL_BASE,
    examples::{ExampleBlock, examples},
    help_url,
};

/// What a docs template reads: the packs of the document and every rule they
/// hold.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct Context {
    /// The packs, in the order asked for.
    pub packs: Vec<PackDoc>,
    /// The rules of `packs`, in reading order.
    pub rules: Vec<RuleDoc>,
}

/// One pack with its sections and the attributes its rules read.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct PackDoc {
    /// The pack id.
    pub id: String,
    /// The title of the pack.
    pub title: String,
    /// What the pack is for, as authored.
    pub(crate) intro: String,
    /// The sections, in reading order.
    pub sections: Vec<SectionDoc>,
    /// The attributes defined by the pack.
    pub(crate) attributes: Vec<AttributeDoc>,
}

/// One section of a pack.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct SectionDoc {
    /// The section id.
    pub(crate) id: String,
    /// The section title.
    pub(crate) title: String,
    /// What the section is for, as authored.
    pub(crate) intro: String,
    /// The page that gives the reason for the section, when the catalog cites one.
    pub(crate) why_url: Option<String>,
    /// The rules of the section, in reading order.
    pub rules: Vec<RuleDoc>,
}

/// One rule, as a document shows it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct RuleDoc {
    /// The rule id, `<pack>/<name>`.
    pub id: String,
    /// The id of the pack that holds the rule.
    pub(crate) pack: String,
    /// The title of the rule.
    pub(crate) title: String,
    /// What the rule requires, trimmed, with its RFC 2119 keyword.
    pub requirement: String,
    /// Why the rule exists.
    pub(crate) context: String,
    /// What follows from the rule, when authored.
    pub(crate) consequences: Option<String>,
    /// The sources the rule was derived from.
    pub(crate) derived_from: Vec<String>,
    /// The status of the rule; `accepted` is the default.
    pub(crate) status: String,
    /// The ids of the rules this one replaces.
    pub(crate) supersedes: Vec<String>,
    /// What the rule is about: its scope subject.
    pub(crate) subject: String,
    /// The languages the rule has settings for; empty means every language.
    pub languages: Vec<String>,
    /// The authored severity.
    pub severity: Option<String>,
    /// The kind of the primary check; null without a check or a severity.
    pub check: Option<String>,
    /// The safety of the fix; null without a fixer.
    pub(crate) fix: Option<String>,
    /// Whether the project checks the rule.
    pub state: State,
    /// The params of the rule.
    pub params: Vec<ParamDoc>,
    /// The canonical example as fenced blocks.
    pub example_blocks: Vec<ExampleBlock>,
    /// The other languages that have examples.
    pub(crate) example_also: Vec<String>,
    /// The page of the rule; null for a rule of the project's own layer.
    pub(crate) help_url: Option<String>,
}

/// Whether a project checks a rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// The project runs the rule.
    Checked,
    /// The project says nothing of the rule: it holds by review.
    Unchecked,
    /// The project turned the rule off.
    Off,
}

/// One param of a rule or an attribute.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ParamDoc {
    /// The param name.
    pub name: String,
    /// What the param tunes.
    pub description: String,
    /// The value without a setting.
    pub default: Value,
    /// The value for the project: what it sets, else the default. Before the
    /// overrides, which apply to some files only.
    pub value: Value,
    /// The defaults that languages set for themselves.
    pub language_defaults: Vec<LanguageDefault>,
}

/// The default a language gives a param.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct LanguageDefault {
    /// The language id.
    pub language: String,
    /// The value for that language.
    pub value: Value,
}

/// One attribute and the params that tune it.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct AttributeDoc {
    /// The attribute id.
    pub id: String,
    /// The field of the subject that carries the value.
    pub(crate) field: String,
    /// The subject the field belongs to.
    pub(crate) subject: String,
    /// What the attribute computes.
    pub(crate) description: String,
    /// The params of the attribute.
    pub params: Vec<ParamDoc>,
}

/// What a project says of its rules.
#[derive(Debug, Clone, Default)]
pub struct ProjectRules {
    /// The ids of the rules the project runs.
    pub checked: BTreeSet<String>,
    /// The ids of the rules the project turned off.
    pub off: BTreeSet<String>,
    /// The params the project resolved, by id of a rule or an attribute.
    pub params: BTreeMap<String, Params>,
}

impl Spec for Context {
    const KIND: &'static str = "DocsContext";
}

impl Context {
    /// The context of the packs named by `packs`, in that order; an unknown id
    /// is skipped.
    pub fn new(catalog: &Catalog, packs: &[&str], project: &ProjectRules) -> Self {
        let packs: Vec<PackDoc> = packs
            .iter()
            .filter_map(|id| catalog.packs().iter().find(|pack| pack.id == *id))
            .map(|pack| PackDoc {
                id: pack.id.clone(),
                title: pack.title.clone(),
                intro: pack.intro.clone(),
                sections: pack
                    .sections
                    .iter()
                    .map(|section| SectionDoc {
                        id: section.id.clone(),
                        title: section.title.clone(),
                        intro: section.intro.clone(),
                        why_url: catalog.why(section).and_then(why_url),
                        rules: section
                            .rules
                            .iter()
                            .map(|rule| RuleDoc::new(rule, project))
                            .collect(),
                    })
                    .collect(),
                attributes: catalog
                    .attributes()
                    .iter()
                    .filter(|attribute| attribute.pack() == pack.id)
                    .map(|a| AttributeDoc::new(a, project))
                    .collect(),
            })
            .collect();
        let rules = packs
            .iter()
            .flat_map(|pack| &pack.sections)
            .flat_map(|section| section.rules.clone())
            .collect();
        Self { packs, rules }
    }
}

impl RuleDoc {
    /// `rule` as a document shows it.
    pub fn new(rule: &Rule, project: &ProjectRules) -> Self {
        let (example_blocks, example_also) = examples(&rule.examples);
        Self {
            id: rule.id().to_owned(),
            pack: rule.pack().to_owned(),
            title: rule.title.clone(),
            requirement: rule.requirement.trim().to_owned(),
            context: rule.context.clone(),
            consequences: rule.consequences.clone(),
            derived_from: rule.provenance.was_derived_from.clone(),
            status: rule.status.to_string(),
            supersedes: rule.supersedes.clone(),
            subject: rule.scope.subject.to_string(),
            languages: rule.languages.keys().cloned().collect(),
            severity: rule.severity.map(|severity| severity.to_string()),
            check: rule
                .primary_check()
                .filter(|_| rule.severity.is_some())
                .map(|check| check.kind.name().to_owned()),
            fix: rule
                .primary_fix()
                .map(|_| rule.fix_safety(None).to_string()),
            state: project.state(rule.id()),
            params: params(
                rule.params.as_ref(),
                project.params.get(rule.id()),
                rule.languages.iter().map(|(name, set)| (name, &set.params)),
            ),
            example_blocks,
            example_also,
            help_url: help_url(rule),
        }
    }
}

impl AttributeDoc {
    /// `attribute` as a document shows it.
    pub fn new(attribute: &Attribute, project: &ProjectRules) -> Self {
        let spec = attribute.spec();
        Self {
            id: attribute.id().to_owned(),
            field: spec.field.clone(),
            subject: spec.subject.name().to_owned(),
            description: spec.description.clone(),
            params: params(
                spec.params.as_ref(),
                project.params.get(attribute.id()),
                spec.languages.iter().map(|(name, set)| (name, &set.params)),
            ),
        }
    }
}

impl ProjectRules {
    fn state(&self, id: &str) -> State {
        if self.checked.contains(id) {
            State::Checked
        } else if self.off.contains(id) {
            State::Off
        } else {
            State::Unchecked
        }
    }
}

/// The page of the principles a section cites, `<page>#<heading>`, as a URL.
fn why_url(reference: &str) -> Option<String> {
    let (page, heading) = reference.split_once('#')?;
    Some(format!("{DOCS_URL_BASE}/docs/{page}.md#{heading}"))
}

fn params<'a>(
    schema: Option<&ParamsSchema>,
    set: Option<&Params>,
    languages: impl Iterator<Item = (&'a String, &'a Map<String, Value>)> + Clone,
) -> Vec<ParamDoc> {
    schema
        .iter()
        .flat_map(|schema| &schema.properties)
        .map(|(name, property)| ParamDoc {
            name: name.clone(),
            description: property.description.clone(),
            default: property.default.clone(),
            value: set
                .and_then(|set| set.get(name))
                .unwrap_or(&property.default)
                .clone(),
            language_defaults: languages
                .clone()
                .filter_map(|(language, set)| {
                    Some(LanguageDefault {
                        language: language.clone(),
                        value: set.get(name)?.clone(),
                    })
                })
                .collect(),
        })
        .collect()
}
