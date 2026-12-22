use std::sync::Arc;

use lighthouse_plugin::{
    Capabilities, CreateFineTuningJobRequest, Error, FineTuningJob, Model, ModelClient, Registry,
};
use lighthouse_spec::Models;

use super::{MAX_FAILURES, Pool, Refusal};

struct Named(Model);

impl ModelClient for Named {
    fn manifest(&self) -> &Model {
        &self.0
    }

    fn train(&self, _: &CreateFineTuningJobRequest) -> Result<FineTuningJob, Error> {
        Err(Error::Failed("no".to_owned()))
    }
}

fn model(id: &str, cost: f64) -> Arc<dyn ModelClient> {
    Arc::new(Named(Model {
        id: id.to_owned(),
        object: "model".to_owned(),
        created: 0,
        owned_by: "test".to_owned(),
        capabilities: Capabilities::default(),
        version: "1".to_owned(),
        deterministic: false,
        abstains: false,
        cost,
    }))
}

#[test]
fn a_model_that_failed_too_often_is_asked_no_more_and_takes_no_budget() {
    let registry = Registry::default();
    let mut bound = Models::default();
    bound.budget = MAX_FAILURES + 1;
    let pool = Pool::over(&bound, &registry, Vec::new());
    let failing = [model("a/m", 1.0)];
    let ask = || pool.ask(&failing, |_| None::<()>, |_| Err("broken".to_owned()));

    for _ in 0..=MAX_FAILURES {
        let refused = ask().map(drop).unwrap_err();
        assert_eq!(refused, Refusal::Failed("broken".to_owned()));
    }

    assert_eq!(pool.tally().usage().calls, MAX_FAILURES);
    // The one request the budget has left goes to another model, which the
    // skipped one took nothing of.
    let other = [model("b/m", 1.0)];
    assert!(pool.ask(&other, |_| None, |_| Ok(())).is_ok());
    let spent = pool.ask(&other, |_| None, |_| Ok(())).map(drop);
    assert_eq!(spent.unwrap_err(), Refusal::Budget);
    assert_eq!(pool.tally().usage().calls, MAX_FAILURES + 1);
}

#[test]
fn a_reference_that_does_not_resolve_is_noted() {
    let registry = Registry::default();
    let bound = Models::default();
    let pool = Pool::over(&bound, &registry, Vec::new());

    assert!(pool.model("nowhere/m").is_none());

    let notices = pool.finish();
    assert_eq!(
        notices,
        ["model `nowhere/m` does not resolve to a declared provider; that binding is skipped"]
    );
}
