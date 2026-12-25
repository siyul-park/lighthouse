//! The projects every pack has: `<pack>/recommended` holds each enforced
//! rule that says it is `recommended`, at its authored severity, and
//! `<pack>/strict` holds every enforced rule. `strict` is present only when it
//! differs: some rule of the pack is not `recommended`.
//! They derive from the rules, so a catalog never lists them.

use super::{Level, Metadata, ProjectSpec, Resource, RuleSetting};
use crate::{Catalog, Pack, Rule};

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
        if rules.iter().any(|d| !d.recommended) {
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
            Some((d.id().to_owned(), RuleSetting::Level(level)))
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

/// Whether the engine runs a rule for the rule: a check of it is a program.
fn runs_as_rule(rule: &Rule) -> bool {
    rule.checks()
        .any(|check| check.kind.block().runs_in_process())
}
