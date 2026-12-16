//! The descriptor of a rule, built in one place from the rule, the
//! project and what this machine can run: how its check and its fix run,
//! whoever makes them. Reports show it; the fix plan of the engine and its
//! availability decide it, the same ones a fix run declines by.

use std::{collections::BTreeMap, path::Path};

use lighthouse_engine::{Availability, FixPlan, Needs};
use lighthouse_model::{Safety, Task};
use lighthouse_report::{Aim, Apply, CheckBy, CheckInfo, Descriptor, FixBy, FixInfo};
use lighthouse_spec::{Catalog, CheckKind, Models, Rule};

use crate::{Result, Session, active_rules, permit::permitted};

/// What the project and the machine decide about running checks and fixes,
/// read once for all the rules a report describes.
pub struct Fixing {
    /// The fix of every rule that has one, models included for the
    /// rules the project lists.
    plan: FixPlan,
    models: Models,
    /// `[sandbox] enabled`: programs run in the sandbox, so it must work.
    sandboxed: bool,
    /// `[fix] unsafe`: an `unsafe` fix is written unasked.
    unsafe_fixes: bool,
}

impl Fixing {
    /// The state of `session`'s project.
    pub fn of(session: &Session) -> Result<Self> {
        let active = active_rules(session)?;
        Ok(Self {
            plan: fix_plan(session, &|id| active.contains(id))?,
            models: session.config.models(session.catalog.projects())?,
            sandboxed: session.config.sandbox().enabled,
            unsafe_fixes: session.config.fix().unsafe_fixes,
        })
    }

    /// The descriptors of the rules `ids` name that have a check, by
    /// rule id, each aimed at all the findings of its rule.
    pub fn all<'a>(
        &self,
        catalog: &Catalog,
        ids: impl IntoIterator<Item = &'a str>,
    ) -> BTreeMap<String, Descriptor> {
        ids.into_iter()
            .filter_map(|id| {
                let rule = catalog.rule(id)?;
                Some((id.to_owned(), self.describe(rule, Aim::Rule(id))?))
            })
            .collect()
    }

    /// How `rule` is checked and fixed here, with the fix aimed at `aim`;
    /// `None` for a rule without a check.
    pub fn describe(&self, rule: &Rule, aim: Aim<'_>) -> Option<Descriptor> {
        let id = rule.id();
        // No language is known here: `by` and what it needs are the rule's
        // own check's; a command in any block needs a program as well.
        let (by, needs) = match &rule.primary_check()?.kind {
            CheckKind::Cel(_) => (CheckBy::Cel, Needs::Nothing),
            CheckKind::Command(_) => (CheckBy::Command, Needs::Program),
            CheckKind::Model(_) => (
                CheckBy::Model,
                Needs::Model {
                    rule: id.to_owned(),
                    task: Task::Classification,
                },
            ),
        };
        let commands = rule
            .checks()
            .any(|check| matches!(check.kind, CheckKind::Command(_)));
        let models = rule
            .checks()
            .any(|check| matches!(check.kind, CheckKind::Model(_)));
        let classifier = Needs::Model {
            rule: id.to_owned(),
            task: Task::Classification,
        };
        let available = Availability::new(self.sandboxed, &self.models);
        let fix = self.plan.get(id).map(|binding| {
            let why = available.of(&binding.needs).err();
            FixInfo {
                by: fix_by(&binding.needs),
                safety: binding.cap,
                runs: why.is_none(),
                why,
                written: (binding.cap == Safety::Unsafe).then_some(self.unsafe_fixes),
                apply: Apply::of(aim, false),
            }
        });
        let brief = fix
            .as_ref()
            .is_none_or(|fix| !fix.runs || fix.safety == Safety::Unsafe);
        Some(Descriptor {
            check: CheckInfo {
                by,
                runs: available.of(&needs).is_ok()
                    && (!commands || available.of(&Needs::Program).is_ok())
                    && (!models || available.of(&classifier).is_ok()),
            },
            fix,
            brief,
        })
    }
}

/// Who makes a fix that needs `needs`.
pub(crate) fn fix_by(needs: &Needs) -> FixBy {
    match needs {
        Needs::Nothing => FixBy::Cel,
        Needs::Program => FixBy::Command,
        Needs::Model { .. } => FixBy::Model,
        Needs::Unserved => FixBy::Rpc,
    }
}

/// The fix of every rule of the catalog: the one it declares, and a
/// model's for the rules the project lists, of those `active` accepts.
pub(crate) fn fix_plan(session: &Session, active: &dyn Fn(&str) -> bool) -> Result<FixPlan> {
    let catalog = &session.catalog;
    let granted = permitted(&session.config, catalog, active)?;
    let plan = FixPlan::from_catalog(catalog);
    let plan = if granted.ids.is_empty() {
        plan
    } else {
        plan.with_model_fixes(catalog, &granted.ids, session.config.fix().scope)
    };
    let rules = session
        .config
        .resolve(Path::new(""), "", catalog.projects())?;
    Ok(plan.with_safety(
        rules
            .iter()
            .filter_map(|(id, rule)| Some((id.clone(), rule.safety?))),
    ))
}
