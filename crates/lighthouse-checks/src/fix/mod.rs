//! Fixes as data: a rule's `fix:` block compiled into a provider of the
//! single `Fixer` interface, the way a declarative check compiles into a
//! `Rule`. A `cel` fix evaluates one expression that returns edits, lowered
//! to the edit IR. A `command` fix is run by the fix run itself, through the
//! one rewrite path it shares with an agent.

pub(crate) mod cel;
mod edits;
mod object;

use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

use lighthouse_model::{
    Safety,
    ucm::{File, FixOutcome, Requirements},
};
use lighthouse_plugin::{Error as PluginError, FixRequest, FixerManifest, ValuesRequest};
use lighthouse_spec::{CelFix, Fix, FixKind, Rule};

use crate::{Composition, Error};

/// The reason a fix gives when its expression returns no edit.
const NO_EDIT: &str = "the fix proposes no edit";

/// A fixer built from a rule's `fix:` blocks.
#[derive(Clone)]
pub(crate) struct Fixer {
    meta: FixerManifest,
    description: String,
    arms: Arc<Arms>,
}

/// The `cel` fixes of a rule by the languages they serve: the rule's own, and
/// the one of each language that gives a block of its own, or a check whose
/// variables the rule's fix would then read. A language whose fix is of
/// another type has none here.
struct Arms {
    default: Option<Arm>,
    languages: BTreeMap<String, Option<Arm>>,
}

/// One `cel` fix, with how far what it proposes can be relied on.
struct Arm {
    fix: cel::EditsFixer,
    safety: Safety,
    requires: Requirements,
}

impl Arms {
    fn of(&self, language: &str) -> Option<&Arm> {
        match self.languages.get(language) {
            Some(own) => own.as_ref(),
            None => self.default.as_ref(),
        }
    }

    fn all(&self) -> impl Iterator<Item = &Arm> {
        self.default
            .iter()
            .chain(self.languages.values().filter_map(Option::as_ref))
    }
}

impl Fixer {
    /// `None` when the rule has no fix, or one of a kind another fixer
    /// serves or that is not yet supported; an error when it cannot compile.
    pub(crate) fn new(comp: &Composition, rule: &Rule) -> Result<Option<Self>, Error> {
        let arm = |fix: Option<&Fix>, language: Option<&str>| -> Result<Option<Arm>, Error> {
            let Some(fix) = fix else {
                return Ok(None);
            };
            Ok(match &fix.kind {
                FixKind::Cel(CelFix { edits, .. }) => Some(Arm {
                    fix: cel::EditsFixer::new(comp, rule, edits, language)?,
                    safety: fix.safety,
                    requires: fix.requirements(Some(comp.cel())),
                }),
                // The fix run itself serves a command and a model. Rpc is not
                // supported yet: the rule keeps its fix, no fixer is built, and
                // the plan declines its findings with that reason. The rest of
                // the pack is unaffected.
                FixKind::Command(_) | FixKind::Model(_) | FixKind::Rpc(_) => None,
            })
        };
        // A rule with no check of its own is checked only in the languages
        // that give one, each of which has the fix compiled against it.
        let default = match rule.check {
            Some(_) => arm(rule.fix.as_ref(), None)?,
            None => None,
        };
        let mut languages = BTreeMap::new();
        for (id, spec) in &rule.languages {
            if spec.check.is_some() || spec.fix.is_some() {
                languages.insert(id.clone(), arm(rule.fix_in(id), Some(id))?);
            }
        }
        let arms = Arms { default, languages };
        if arms.all().next().is_none() {
            return Ok(None);
        }
        let mut requires = Vec::new();
        for fix in rule.fixes() {
            for capability in fix.requirements(Some(comp.cel())).capabilities() {
                if !requires.contains(&capability) {
                    requires.push(capability);
                }
            }
        }
        Ok(Some(Self {
            meta: FixerManifest {
                id: rule.id().to_owned(),
                requires,
            },
            description: rule.title.clone(),
            arms: Arc::new(arms),
        }))
    }
}

impl lighthouse_plugin::Fixer for Fixer {
    fn manifest(&self) -> &FixerManifest {
        &self.meta
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        let language = request
            .project
            .file(&request.finding.file)
            .map(File::analysis_language)
            .unwrap_or_default();
        let Some(arm) = self.arms.of(language) else {
            return Ok(FixOutcome::declined(format!(
                "the rule has no fix for language `{language}`"
            )));
        };
        Ok(match arm.fix.lower(&self.meta.id, request)? {
            Ok(ops) if ops.is_empty() => FixOutcome::declined(NO_EDIT),
            Ok(ops) => FixOutcome::Proposed {
                description: self.description.clone(),
                ops,
                safety: arm.safety,
            },
            Err(reason) => FixOutcome::declined(reason),
        })
    }

    fn requirements_in(&self, language: &str) -> Cow<'_, Requirements> {
        self.arms
            .of(language)
            .map_or_else(Default::default, |arm| Cow::Borrowed(&arm.requires))
    }

    fn values(&self, request: &ValuesRequest) -> Result<serde_json::Value, PluginError> {
        let language = request
            .project
            .file(request.file)
            .map(File::analysis_language)
            .unwrap_or_default();
        match self.arms.of(language) {
            Some(arm) => arm.fix.values(&self.meta.id, request),
            None => Ok(serde_json::Value::Null),
        }
    }
}
