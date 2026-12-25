//! `lighthouse model rebuild`: makes the artifacts of the attached models that
//! a machine does not have, from the labels they learned from. A model is a
//! file named by its digest, kept out of git; a fresh clone has the log that
//! attaches it and not the file.

use std::path::Path;

use lighthouse_ml::rebuild::{Learned, Status};
use lighthouse_spec::Rule;
use lighthouse_store::Records;
use schemars::JsonSchema;
use serde::Serialize;

use super::{Labelling, attached, train::labelled};
use crate::{Result, RuleSet, Session};

/// What to rebuild.
pub struct RebuildRequest {
    /// Rule ids or globs; every rule with an attached model when empty.
    pub rules: Vec<String>,
    pub labelling: Labelling,
}

/// How the model attached to a rule came out: a row of the `ModelRebuild`
/// kind.
#[derive(Debug, Serialize, JsonSchema)]
pub struct Rebuilt {
    pub rule: String,
    pub model: String,
    pub status: Status,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Makes the missing artifact of every selected attached model again.
pub fn rebuild(request: &RebuildRequest) -> Result<Vec<Rebuilt>> {
    let asked = &request.labelling;
    let session = Session::load(&asked.dir, asked.config.as_deref(), &asked.user)?;
    let named = RuleSet::new(&request.rules)?;
    let records = Records::read(&session.root)?;
    let store = request.labelling.sessions()?.remove(0).1.store;
    let session = session.stored_in(&store);
    let mut rows = Vec::new();
    for (id, model) in attached(&session.root, &session.catalog)? {
        let Some(rule) = session.catalog.rule(&id).filter(|_| named.matches(&id)) else {
            continue;
        };
        let (status, detail) = restore(request, &session, &records, rule, &model)?;
        rows.push(Rebuilt {
            rule: id,
            model,
            status,
            detail,
        });
    }
    Ok(rows)
}

fn restore(
    request: &RebuildRequest,
    session: &Session,
    records: &Records,
    rule: &Rule,
    model: &str,
) -> Result<(Status, Option<String>)> {
    let Some(learned) = Learned::parse(model) else {
        let note = "a service, not a file";
        return Ok((Status::NotLocal, Some(note.to_owned())));
    };
    let store = &session.store;
    if let Some(found) = learned.check(store)? {
        return Ok(found);
    }
    let Some(attached) = attached_dataset(records, rule, model) else {
        let note = "the revision that attached it names no training file";
        return Ok((Status::NotRebuildable, Some(note.to_owned())));
    };
    let (engine, _) = session.engine()?;
    let trainer = engine.model(learned.trainer)?;
    learned.rebuild(trainer.as_ref(), store, rule.id(), &attached, || {
        today(request, rule, &learned, store)
    })
}

/// The digest of the dataset today's labels make for the model's trainer.
fn today(request: &RebuildRequest, rule: &Rule, learned: &Learned, store: &Path) -> Result<String> {
    let labelled = labelled(&request.labelling, rule.id(), Some(learned.trainer), None)?;
    labelled.rows.write(store, &labelled.rule)
}

/// The dataset the revision that attached `model` to `rule` names.
fn attached_dataset(records: &Records, rule: &Rule, model: &str) -> Option<String> {
    let key = rule.key();
    let attaching = records
        .revisions
        .iter()
        .rev()
        .find(|r| r.spec.rule == key && r.spec.model.as_deref() == Some(model))?;
    let file = attaching.spec.evaluation.get("trainingFile")?;
    file.as_str().map(str::to_owned)
}
