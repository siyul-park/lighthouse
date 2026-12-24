use std::{collections::BTreeMap, fmt};

use lighthouse_model::{Params, Safety, Severity};
use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize, de};
use serde_json::Value;

use super::models::{Evaluation, Names};

/// Rule id to its configured level and params.
pub type Rules = BTreeMap<String, RuleConfig>;

/// What a project says about one attribute: values for its params.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttributeSetting {
    #[serde(default, skip_serializing_if = "Params::is_empty")]
    pub(crate) params: Params,
}

/// What a project says about one rule: a level, and params for it.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleConfig {
    /// `None` disables the rule.
    pub level: Option<Severity>,
    pub params: Params,
    /// Whether generated code is checked by this rule; `None` leaves it to
    /// the project's `generated.check` and the rule's scope.
    pub generated: Option<bool>,
    /// The models that judge this rule, before the project's
    /// `models.classification`.
    pub classification: Option<Vec<String>>,
    /// The agent that fixes this rule by editing files, before the
    /// project's `models.agent`.
    pub agent: Option<Vec<String>>,
    /// The safety every fix of this rule has, whoever makes it, whatever
    /// the rule and the provider claim.
    pub safety: Option<Safety>,
    /// How `lighthouse eval` judges this rule's check.
    pub evaluation: Option<Evaluation>,
    /// The layers that set the level, in the order they applied; empty for a
    /// rule not resolved from a project.
    pub precedence: Precedence,
}

/// The layers a rule's level went through. Provenance, not part of what a
/// rule says: it never takes part in equality.
#[derive(Debug, Clone, Default, Eq, Serialize, JsonSchema)]
#[serde(transparent)]
pub struct Precedence(pub Vec<Step>);

impl PartialEq for Precedence {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// One layer that set a rule's level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub stage: Stage,
    /// The file the project was read from, or its name when it is shared.
    pub source: String,
    /// For an override, which one and what it selects: `overrides[1]: files
    /// internal/**`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matched: Option<String>,
    pub level: Level,
}

/// Where a layer of a project's rules comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    /// The severity the rule itself authors: the first layer of a
    /// finding's precedence, before any project says otherwise.
    Authored,
    /// A project the resolved one extends (a pack's `recommended`, a shared
    /// project).
    Extends,
    /// The `rules` of the resolved project.
    Project,
    /// An `[[overrides]]` entry the file matched.
    Override,
}

impl RuleConfig {
    /// A rule at `level`, with nothing else said.
    pub fn new(level: Option<Severity>) -> Self {
        Self {
            level,
            params: Params::new(),
            generated: None,
            classification: None,
            agent: None,
            safety: None,
            evaluation: None,
            precedence: Precedence::default(),
        }
    }
}

impl From<RuleSetting> for RuleConfig {
    fn from(setting: RuleSetting) -> Self {
        match setting {
            RuleSetting::Level(level) => Self::new(level.into()),
            RuleSetting::Detailed(detail) => Self {
                params: detail.params,
                generated: detail.generated,
                classification: detail
                    .classification
                    .map(|names| names.iter().map(str::to_owned).collect()),
                agent: detail
                    .agent
                    .map(|names| names.iter().map(str::to_owned).collect()),
                safety: detail.safety,
                evaluation: detail.evaluation,
                ..Self::new(detail.level.into())
            },
        }
    }
}

/// How a rule is written in a spec: `warn`, `off`, or
/// `{ level: warn, params: { max: 10 } }`.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum RuleSetting {
    Level(Level),
    Detailed(RuleDetail),
}

impl<'de> Deserialize<'de> for RuleSetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match Value::deserialize(deserializer)? {
            Value::String(text) => level_of(&text).map(Self::Level).map_err(de::Error::custom),
            table @ Value::Object(_) => serde_json::from_value(table)
                .map(Self::Detailed)
                .map_err(de::Error::custom),
            _ => Err(de::Error::custom(
                "a rule is a level string or a table with `level`",
            )),
        }
    }
}

/// A level with params.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RuleDetail {
    #[serde(deserialize_with = "level_field")]
    pub level: Level,
    /// The rule's params, as its own schema declares them.
    #[serde(default, skip_serializing_if = "Params::is_empty")]
    pub params: Params,
    /// Check generated code with this rule (`true`) or not (`false`),
    /// whatever the rule's scope and the project's `generated.check` say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) generated: Option<bool>,
    /// The model, or the route of several, that judges this rule, before
    /// the project's `models.classification`. When it abstains, the subject is
    /// left to agent review.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) classification: Option<Names>,
    /// The agent, or the route of several, that fixes this rule by
    /// editing files, before the project's `models.agent`. Findings bound to
    /// different agents in one file are fixed by one run each.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) agent: Option<Names>,
    /// The safety of every fix of this rule, applied last: `safe` writes
    /// them with `--fix` (the agent writes them here), `unsafe` previews them
    /// until `--unsafe-fixes`. Where layers disagree, `unsafe` wins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) safety: Option<Safety>,
    /// How `lighthouse eval` judges this rule's check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) evaluation: Option<Evaluation>,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Authored => "authored",
            Self::Extends => "extends",
            Self::Project => "project",
            Self::Override => "override",
        })
    }
}

impl fmt::Display for Step {
    /// `override error (lighthouse.toml, overrides[0]: files src/**)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} ({}", self.stage, self.level, self.source)?;
        if let Some(matched) = &self.matched {
            write!(f, ", {matched}")?;
        }
        f.write_str(")")
    }
}

/// A level a project can set: a severity, or `off`, which only
/// configuration has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Error,
    Warn,
    Info,
    Off,
}

impl From<Level> for Option<Severity> {
    fn from(level: Level) -> Self {
        match level {
            Level::Error => Some(Severity::Error),
            Level::Warn => Some(Severity::Warn),
            Level::Info => Some(Severity::Info),
            Level::Off => None,
        }
    }
}

impl From<Option<Severity>> for Level {
    fn from(severity: Option<Severity>) -> Self {
        match severity {
            Some(Severity::Error) => Self::Error,
            Some(Severity::Warn) => Self::Warn,
            Some(Severity::Info) => Self::Info,
            None => Self::Off,
        }
    }
}

impl fmt::Display for Level {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Off => "off",
        })
    }
}

/// Where the rules being merged come from: what a [`Step`] records.
pub(crate) struct Place<'a> {
    pub(crate) stage: Stage,
    pub(crate) source: &'a str,
    pub(crate) matched: Option<String>,
}

/// Later level replaces the earlier one; params merge per key, later wins,
/// and an object-valued param (a limit per role) merges per key too; a
/// model route, an agent route and an evaluation policy the later sets replace
/// the earlier; a safety does too, unless either is `unsafe`.
pub(crate) fn merge(into: &mut Rules, from: &Rules, at: &Place) {
    for (id, next) in from {
        let step = Step {
            stage: at.stage.clone(),
            source: at.source.to_owned(),
            matched: at.matched.clone(),
            level: next.level.into(),
        };
        match into.get_mut(id) {
            Some(prev) => {
                prev.precedence.0.push(step);
                prev.level = next.level;
                for (key, value) in &next.params {
                    let merged = match prev.params.get(key) {
                        Some(before) => crate::params::merge(before, value),
                        None => value.clone(),
                    };
                    prev.params.insert(key.clone(), merged);
                }
                prev.generated = next.generated.or(prev.generated);
                prev.evaluation = next.evaluation.or(prev.evaluation);
                if next.classification.is_some() {
                    prev.classification.clone_from(&next.classification);
                }
                if next.agent.is_some() {
                    prev.agent.clone_from(&next.agent);
                }
                prev.safety = match (prev.safety, next.safety) {
                    (Some(Safety::Unsafe), _) | (_, Some(Safety::Unsafe)) => Some(Safety::Unsafe),
                    (before, after) => after.or(before),
                };
            }
            None => {
                let mut first = next.clone();
                first.precedence = Precedence(vec![step]);
                into.insert(id.clone(), first);
            }
        }
    }
}

/// Merges the params `from` sets over those `into` has, per key; an
/// object-valued param merges per key too.
pub(crate) fn merge_attributes(
    into: &mut BTreeMap<String, Params>,
    from: &BTreeMap<String, AttributeSetting>,
) {
    for (id, setting) in from {
        merge_params(into.entry(id.clone()).or_default(), &setting.params);
    }
}

/// Merges the `params` over the params `into` has, per key.
pub(crate) fn merge_params(into: &mut Params, params: &Params) {
    for (key, value) in params {
        let merged = match into.get(key) {
            Some(before) => crate::params::merge(before, value),
            None => value.clone(),
        };
        into.insert(key.clone(), merged);
    }
}

fn level_field<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Level, D::Error> {
    let text = String::deserialize(deserializer)?;
    level_of(&text).map_err(de::Error::custom)
}

fn level_of(text: &str) -> Result<Level, String> {
    match text {
        "error" => Ok(Level::Error),
        "warn" => Ok(Level::Warn),
        "info" => Ok(Level::Info),
        "off" => Ok(Level::Off),
        "review" => Err("`review` is not a level any more; use `info`".to_owned()),
        other => Err(format!(
            "unknown level `{other}` (expected error, warn, info or off)"
        )),
    }
}
