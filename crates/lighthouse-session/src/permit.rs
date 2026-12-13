//! The permission to fix by a model: the rules `[fix] rules` lists
//! that an agent can be given.

use std::collections::BTreeSet;

use lighthouse_spec::{Catalog, Config, FixKind, Rule};

use crate::{Result, Selector};

/// Which rules a model may fix.
pub(crate) struct Permitted {
    /// Rules with a check and no fix of their own, or a fix by a model,
    /// that the project lists.
    pub(crate) ids: BTreeSet<String>,
    /// What is wrong with the list, one line each.
    pub(crate) warnings: Vec<String>,
}

/// The rules of `catalog` that `config` lists for a model fix. A pattern
/// that matches no rule `active` accepts is a warning naming it.
pub(crate) fn permitted(
    config: &Config,
    catalog: &Catalog,
    active: &dyn Fn(&str) -> bool,
) -> Result<Permitted> {
    let selector = Selector::new(&config.fix().rules)?;
    let known = catalog.rules().map(Rule::id).filter(|id| active(id));
    let (listed, unmatched) = selector.resolve(known);
    let fixable = |id: &String| {
        catalog.rule(id).is_some_and(|d| {
            d.check.is_some()
                && d.fix
                    .as_ref()
                    .is_none_or(|fix| matches!(fix.kind, FixKind::Model { .. }))
        })
    };
    Ok(Permitted {
        ids: listed.into_iter().filter(fixable).collect(),
        warnings: unmatched
            .into_iter()
            .map(|pattern| format!("`[fix] rules` lists `{pattern}`, which matches no active rule"))
            .collect(),
    })
}
