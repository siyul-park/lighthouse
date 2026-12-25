//! The models a project binds to its rules.

use std::{collections::BTreeMap, path::Path};

use lighthouse_model::ModelRef;
use lighthouse_spec::Catalog;
use lighthouse_store::Records;
use schemars::JsonSchema;
use serde::Serialize;

use crate::{Result, RuleSet, Session};

/// One model and what it is bound to.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct BoundModel {
    /// `<provider>/<model>`.
    pub model: String,
    /// The rule it judges; none for the classification and agent
    /// models.
    pub rule: Option<String>,
    pub binding: Binding,
    /// Whether asking it reaches a service outside the machine.
    pub remote: bool,
}

/// Where a binding comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Binding {
    /// `models.classification`: the model for rules nothing else binds.
    Classification,
    /// `models.agent`: the agent that fixes by changing files.
    Agent,
    /// A rule of the configuration names it for classification.
    #[serde(rename = "rule-classification")]
    RuleClassification,
    /// A rule of the configuration names it for the agent.
    #[serde(rename = "rule-agent")]
    RuleAgent,
    /// A trained model attached by an approved revision.
    Attached,
}

/// The models of the project bound to rules matching `rules` (ids and
/// globs; all when empty), in a stable order.
pub fn bound_models(session: &Session, rules: &[String]) -> Result<Vec<BoundModel>> {
    let catalog = &session.catalog;
    let bound = session.config.models(catalog.projects())?;
    let known: Vec<&str> = catalog.rules().map(|d| d.id()).collect();
    let named = RuleSet::new(rules)?;
    named.expand(known.iter().copied())?;
    let remote = |model: &str| {
        ModelRef::parse(model)
            .and_then(|model| bound.provider(model.provider))
            .is_some_and(|provider| provider.remote(session.config.sandbox()))
    };
    let mut found = Vec::new();
    let mut bind = |model: &String, rule: Option<&str>, binding| {
        found.push(BoundModel {
            model: model.clone(),
            rule: rule.map(str::to_owned),
            binding,
            remote: remote(model),
        });
    };
    if named.is_empty() {
        for model in &bound.classification {
            bind(model, None, Binding::Classification);
        }
        for model in &bound.agent {
            bind(model, None, Binding::Agent);
        }
    }
    for (rule, models) in bound.routes() {
        if named.matches(rule) {
            for model in models {
                bind(model, Some(rule), Binding::RuleClassification);
            }
        }
    }
    for (rule, models) in bound.agent_routes() {
        if named.matches(rule) {
            for model in models {
                bind(model, Some(rule), Binding::RuleAgent);
            }
        }
    }
    for (rule, model) in &attached(&session.root, catalog)? {
        if named.matches(rule) {
            bind(model, Some(rule.as_str()), Binding::Attached);
        }
    }
    Ok(found)
}

/// Whether the project binds a model that reaches a service outside the
/// machine; yes when its bindings cannot be read.
pub fn remote_bound(session: &Session) -> bool {
    !bound_models(session, &[]).is_ok_and(|models| !models.iter().any(|m| m.remote))
}

/// The model each rule is bound to by an approved revision, by rule
/// id.
pub(crate) fn attached(root: &Path, catalog: &Catalog) -> Result<BTreeMap<String, String>> {
    Ok(bound_ids(&Records::read(root)?, catalog))
}

/// [`attached`] of records already read.
pub(crate) fn bound_ids(records: &Records, catalog: &Catalog) -> BTreeMap<String, String> {
    let named = |key: &str| {
        catalog
            .rules()
            .find(|d| d.is_key(key))
            .map(|d| d.id().to_owned())
    };
    records
        .attached()
        .into_iter()
        .filter_map(|(rule, model)| Some((named(&rule)?, model)))
        .collect()
}
