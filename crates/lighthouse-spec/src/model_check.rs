//! The `model` check: a rule only a model can judge. It is the same
//! runtime as a `cel` check whose `where` is false and whose `abstain` is the
//! model check's `where`: the subjects it picks are put to the models the rule
//! is bound to.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    CelCheck, Env, Select, Subject,
    check::{Identity, Variable},
    expression::compile_problem,
};

/// A check a model answers. The subjects `where` picks are put to the models
/// the rule is bound to, with the rule's examples as their few shots.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ModelCheck {
    /// What the check looks at, as a `cel` check's `select` does. Default:
    /// what the rule's `scope.subject` is about. Only subjects of a file can
    /// be judged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub select: Option<Select>,
    /// Named intermediate values for `where`, evaluated in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    /// CEL over the selected value that picks the subjects worth asking
    /// about; aim for recall. Default: every subject that matches the rule's
    /// scope.
    #[serde(default, rename = "where", skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
    /// What the model is told. Default: the rule's requirement.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    /// What makes a finding the same one from run to run, as for a `cel` check.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<Identity>,
}

impl ModelCheck {
    /// The `cel` check this one is: never a finding by itself, every selected
    /// subject goes to the models, and a `fail` is reported with the model's
    /// reason. `None` for a rule that names nothing to select.
    pub fn as_cel(&self, subject: Subject) -> Option<CelCheck> {
        let select = self.select.or_else(|| Select::of(subject))?;
        Some(CelCheck {
            select: Some(select),
            variables: self.variables.clone(),
            condition: "false".to_owned(),
            message: String::new(),
            evidence: BTreeMap::new(),
            at: None,
            identity: self.identity.clone(),
            abstain: Some(self.condition.clone().unwrap_or_else(|| "true".to_owned())),
            prompt: self.prompt.clone(),
        })
    }

    /// The first problem with the check for a rule about `subject`.
    pub(crate) fn problem(&self, cel: &Env, subject: Subject) -> Option<String> {
        // A rule about a project has nothing to select by default and stays
        // with agent review; its `where` must still compile.
        let Some(check) = self.as_cel(subject) else {
            return compile_problem(cel, "check where", self.condition.as_deref()?);
        };
        check
            .problem(cel)
            .map(|p| p.replacen("check abstain", "check where", 1))
    }
}
