//! The permission to fix by a model: the rules `[spec.fix] rules` lists
//! that an agent can be given.

use std::collections::BTreeSet;

use lighthouse_spec::{Catalog, Config, Rule};

use crate::{Result, RuleSet};

/// Which rules a model may fix.
pub(crate) struct Permitted {
    /// Rules with a check and no fix of their own, or a fix by a model,
    /// that the project lists.
    pub(crate) ids: BTreeSet<String>,
    /// What is wrong with the list, one line each.
    pub(crate) notices: Vec<String>,
}

/// The rules of `catalog` that `config` lists for a model fix. A pattern
/// that matches no rule `active` accepts is named in a notice.
pub(crate) fn permitted(
    config: &Config,
    catalog: &Catalog,
    active: &dyn Fn(&str) -> bool,
) -> Result<Permitted> {
    let named = RuleSet::new(&config.fix().rules)?;
    let known = catalog.rules().map(Rule::id).filter(|id| active(id));
    let (listed, unmatched) = named.resolve(known);
    let fixable = |id: &String| {
        catalog
            .rule(id)
            .is_some_and(|d| d.has_check() && d.fixes().all(|fix| !fix.deterministic()))
    };
    Ok(Permitted {
        ids: listed.into_iter().filter(fixable).collect(),
        notices: unmatched
            .into_iter()
            .map(|pattern| {
                format!("`[spec.fix] rules` lists `{pattern}`, which matches no active rule")
            })
            .collect(),
    })
}
