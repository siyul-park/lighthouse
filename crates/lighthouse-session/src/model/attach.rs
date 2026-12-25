//! `lighthouse model attach` and `model detach`: the revisions that bind a
//! model to a rule and unbind it. Attaching evaluates the model first and
//! writes nothing unless the evaluation allows it.

use std::path::Path;

use lighthouse_ml::attach::{attachable, evidence};
use lighthouse_model::{Attribution, now};
use lighthouse_plugin::{State, request_of};
use lighthouse_spec::Rule;
use lighthouse_store::{Change, Records, RevisionSpec, append_revision};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

use super::{EvalReport, EvalRequest, eval};
use crate::environment::User;
use crate::{Result, Session};

/// What came of asking to attach a model: the `ModelAttach` kind.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Attachment {
    pub rule: String,
    pub model: String,
    /// The revision that attached it; none when it was refused.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// Why the evaluation does not allow it; none when it was attached.
    #[serde(rename = "refused", skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    /// The numbers the gate looked at, as a revision records them.
    pub evaluation: Value,
    #[serde(skip)]
    pub report: EvalReport,
}

/// The revision that detached a model: the `ModelDetach` kind.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Detachment {
    pub revision: String,
    pub rule: String,
    pub model: String,
}

/// Evaluates `request.model` as the first layer of the rule and, when the
/// evaluation allows it, appends the revision that attaches it.
pub fn attach(request: &EvalRequest, approval: Attribution) -> Result<Attachment> {
    let model = request
        .model
        .clone()
        .ok_or("--model names the model to attach")?;
    let asked = &request.labelling;
    let session = Session::load(&asked.dir, asked.config.as_deref(), &asked.user)?;
    let rule = session
        .catalog
        .rule(&request.rule)
        .ok_or_else(|| format!("unknown rule `{}`", request.rule))?;
    let records = Records::read(&session.root)?;
    let report = eval(request)?;
    let evaluation = evidence(&report)?;
    let mut reasons = attachable(&report);
    if records.attached().get(rule.key()) == Some(&model) {
        reasons.push(format!("`{model}` is already attached"));
    }
    if reasons.is_empty()
        && let Err(why) = ask(&session, rule, &model)
    {
        reasons.push(format!("this project cannot ask `{model}`: {why}"));
    }
    let revision = if reasons.is_empty() {
        Some(append(
            &session,
            &records,
            rule,
            approval,
            Some(&model),
            evaluation.clone(),
        )?)
    } else {
        None
    };
    Ok(Attachment {
        rule: rule.id().to_owned(),
        model,
        revision,
        reasons,
        evaluation,
        report,
    })
}

/// Appends the revision that unbinds the model of `rule`.
pub fn detach(
    dir: &Path,
    config: Option<&Path>,
    user: &User,
    rule: &str,
    approval: Attribution,
) -> Result<Detachment> {
    let session = Session::load(dir, config, user)?;
    let found = session
        .catalog
        .rule(rule)
        .ok_or_else(|| format!("unknown rule `{rule}`"))?;
    let records = Records::read(&session.root)?;
    let model = records
        .attached()
        .remove(found.key())
        .ok_or_else(|| format!("no model is attached to `{rule}`"))?;
    let revision = append(
        &session,
        &records,
        found,
        approval,
        None,
        json!({ "detached": model }),
    )?;
    Ok(Detachment {
        revision,
        rule: found.id().to_owned(),
        model,
    })
}

/// Puts `rule` to `model` as `session`, the project that takes the binding,
/// would: the models it was evaluated with may lie in the store of another
/// repository. A provider that cannot load it says why.
fn ask(session: &Session, rule: &Rule, model: &str) -> Result<()> {
    let (engine, _) = session.engine()?;
    let nothing = State {
        language: String::new(),
        file: String::new(),
        text: String::new(),
        attributes: Value::Null,
        neighbors: Vec::new(),
    };
    let asked = rule.references();
    engine
        .model(model)?
        .classify(&request_of(nothing, asked.values().take(1)))?;
    Ok(())
}

/// Appends a minor revision of `rule` on top of its latest to the log of
/// `session`, approved by `approval`, binding `model` (none unbinds), and
/// gives its id.
fn append(
    session: &Session,
    records: &Records,
    rule: &Rule,
    approval: Attribution,
    model: Option<&str>,
    evaluation: Value,
) -> Result<String> {
    let key = rule.key();
    Ok(append_revision(
        &session.root,
        RevisionSpec {
            rule: key.to_owned(),
            parent: records.latest(key).map(|latest| latest.id.clone()),
            meaning_version: Some(rule.meaning_version()),
            check_revision: Some(rule.check_revision(None)),
            change: Change::Minor,
            evaluation,
            approval,
            model: model.map(str::to_owned),
            generated_at_time: now(),
        },
    )?)
}
