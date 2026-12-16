//! `lighthouse model train`: collects the labelled subjects of a rule the
//! way evaluation does, in each repository the labels are about, and hands
//! them to the host's training (`lighthouse_ml::train`).

use lighthouse_engine::{Engine, ModelOptions};
use lighthouse_ml::References;
use lighthouse_ml::train::{Fit, Rows, Trained};

use super::{Labelling, Repo, examples, labelling};
use crate::{CheckRequest, Result, Session, check::check_owning};

/// What to train.
pub struct TrainRequest {
    pub rule: String,
    /// The model to train (`<provider>/<model>`); else the rule's bound
    /// model.
    pub model: Option<String>,
    /// A model whose answers on unlabelled subjects are labels too, at the
    /// weight of a model: a `fail` where it is sure of one, a `pass` where it
    /// is sure of the other.
    pub from_model: Option<String>,
    pub labelling: Labelling,
}

/// What the repositories gave to a training run: the rows of all of them, and
/// what the first one trains with.
pub(super) struct Labelled {
    pub(super) rows: Rows,
    /// The model trained: `model`, else the one bound to the rule.
    pub(super) reference: Option<String>,
    pub(super) rule: References,
    /// The engine of the first repository's run, which builds the models.
    pub(super) engine: Engine,
    /// The store of the first repository's project.
    pub(super) store: std::path::PathBuf,
}

/// Trains the model on the labels of the rule.
pub fn train(request: &TrainRequest) -> Result<Trained> {
    let labelled = labelled(
        &request.labelling,
        &request.rule,
        request.model.as_deref(),
        request.from_model.as_deref(),
    )?;
    let model = labelled
        .reference
        .as_deref()
        .map(|r| labelled.engine.model(r))
        .transpose()?;
    let fit = Fit {
        root: &labelled.store,
        reference: labelled.reference.as_deref(),
        rule: &labelled.rule,
        model: model.as_deref(),
    };
    lighthouse_ml::train::train(labelled.rows, &fit)
}

/// The labelled subjects of `rule` in each repository the labels are
/// about, for the model `model` and, when given, taught by `from_model`.
pub(super) fn labelled(
    labelling: &Labelling,
    rule: &str,
    model: Option<&str>,
    from_model: Option<&str>,
) -> Result<Labelled> {
    let mut first: Option<Labelled> = None;
    for (at, (repo, session)) in labelling.sessions()?.iter().enumerate() {
        let one = gather(labelling, repo, session, rule, model, from_model, at == 0)?;
        match first.as_mut() {
            Some(first) => first.rows.extend(one.rows),
            None => first = Some(one),
        }
    }
    first.ok_or_else(|| "nothing to train on".into())
}

/// The labelled subjects of the repository of `session`. The examples are
/// subjects in the first repository only.
fn gather(
    labelling: &Labelling,
    repo: &Repo,
    session: &Session,
    rule: &str,
    model: Option<&str>,
    from_model: Option<&str>,
    first: bool,
) -> Result<Labelled> {
    let binding = session.config.models(session.catalog.projects())?;
    let (checked, engine) = check_owning(
        session,
        &CheckRequest {
            rules: vec![rule.to_owned()],
            store: false,
            cache: false,
            models: ModelOptions {
                off: true,
                collect: true,
                ..ModelOptions::default()
            },
            ..CheckRequest::default()
        },
    )?;
    let found = checked
        .catalog
        .rule(rule)
        .ok_or_else(|| format!("unknown rule `{rule}`"))?;
    let reference = model
        .map(str::to_owned)
        .or_else(|| {
            let route = binding.route(rule);
            route.and_then(|models| models.first()).cloned()
        })
        .or_else(|| binding.classification.first().cloned());
    let examples = if first {
        let models = ModelOptions {
            off: true,
            ..ModelOptions::default()
        };
        examples::labels(session, found, rule, &models)?
    } else {
        Vec::new()
    };
    let table = labelling.table_of(repo);
    let labels = labelling::labels(
        session,
        found,
        table.as_ref(),
        reference.as_deref(),
        examples,
    )?;
    let rule_ref = found.references();
    let teacher = from_model
        .map(|teacher| engine.model(teacher))
        .transpose()?;
    let rows = Rows::of(
        &labels,
        &checked.run.questions,
        teacher.as_deref(),
        &rule_ref,
    )?;
    drop(teacher);
    Ok(Labelled {
        rows,
        reference,
        rule: rule_ref,
        store: session.store.clone(),
        engine,
    })
}
