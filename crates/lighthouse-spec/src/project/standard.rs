//! The projects every pack has: `<pack>/recommended` holds each enforced
//! rule that says it is `recommended`, at its authored severity, and
//! `<pack>/strict` holds every enforced rule and also enables params marked
//! `strictDefault` and every value of a partially enabled enum param.
//! `strict` is present only when it differs: some rule of the pack has such a
//! param or is not `recommended`.
//! They derive from the rules, so a catalog never lists them.

use lighthouse_model::Params;
use serde_json::Value;

use super::{Level, Metadata, ProjectSpec, Resource, RuleSetting, rules::RuleDetail};
use crate::{Catalog, Pack, ParamType, Rule, params::KINDS};

/// The standard projects of every pack of `catalog`, pack by pack.
pub(crate) fn standard(catalog: &Catalog) -> Vec<Resource<ProjectSpec>> {
    let mut projects = Vec::new();
    for pack in catalog.packs() {
        let rules: Vec<&Rule> = pack
            .sections
            .iter()
            .flat_map(|s| &s.rules)
            .filter(|d| runs_as_rule(d) && d.enforced())
            .collect();
        projects.push(project(pack, &rules, false));
        if rules
            .iter()
            .any(|d| !d.recommended || strict_params(d).is_some())
        {
            projects.push(project(pack, &rules, true));
        }
    }
    projects
}

fn project(pack: &Pack, rules: &[&Rule], strict: bool) -> Resource<ProjectSpec> {
    let rules = rules
        .iter()
        .filter(|d| strict || d.recommended)
        .filter_map(|d| {
            let level = Level::from(Some(d.severity?));
            let setting = match strict_params(d).filter(|_| strict) {
                Some(params) => RuleSetting::Detailed(RuleDetail {
                    level,
                    params,
                    generated: None,
                    classification: None,
                    agent: None,
                    safety: None,
                    evaluation: None,
                }),
                None => RuleSetting::Level(level),
            };
            Some((d.id().to_owned(), setting))
        })
        .collect();

    let name = if strict { "strict" } else { "recommended" };
    Resource::new(
        Metadata::named(format!("{}/{name}", pack.id)),
        ProjectSpec {
            rules,
            ..ProjectSpec::default()
        },
    )
}

/// Params that the strict preset enables beyond the recommended defaults.
fn strict_params(rule: &Rule) -> Option<Params> {
    let schema = rule.params.as_ref()?;
    let mut values = Vec::new();
    for (name, property) in &schema.properties {
        if property.strict_default {
            let value = match property.kind {
                Some(ParamType::Boolean) => Value::Bool(true),
                Some(ParamType::Array) => {
                    let items = property.items.as_deref()?;
                    if items.values.is_empty() {
                        return None;
                    }
                    Value::Array(items.values.clone())
                }
                _ => return None,
            };
            values.push((name.clone(), value));
            continue;
        }
        // Existing enum params may deliberately enable only a subset by
        // default. Strict enables the full enum without requiring each rule to
        // invent a kind for a single concern.
        if name == KINDS {
            let all = &property.items.as_ref()?.values;
            let enabled = property.default.as_array()?;
            if all.iter().any(|kind| !enabled.contains(kind)) {
                values.push((name.clone(), Value::Array(all.clone())));
            }
        }
    }
    (!values.is_empty()).then(|| Params::from_iter(values))
}

/// Whether the engine runs a rule for the rule: a check of it is a program.
fn runs_as_rule(rule: &Rule) -> bool {
    rule.checks()
        .any(|check| check.kind.block().runs_in_process())
}
