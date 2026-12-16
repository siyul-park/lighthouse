//! What the project and the machine allow, said once for a rule, a command, a
//! plugin and a model.

use lighthouse_engine::{Environment, Place};
use lighthouse_model::{
    Task, Unavailable,
    ucm::{Requirement, Requirements, Unmet},
};
use lighthouse_spec::{Config, Models};

use crate::support::*;

/// The models a project binds: an agent that edits, a classifier of the
/// plugin that serves `local`, and `extra` besides.
fn models(extra: &str) -> Models {
    let config = Config::parse_inline(&format!(
        "[models]\nagent = \"agent/m\"\nclassification = \"local/m\"\n{extra}[models.providers.agent]\ncommand = [\"sh\", \"agent.sh\"]\n"
    ))
    .unwrap();
    config
        .models(lighthouse_test_support::bundled().projects())
        .unwrap()
}

fn needs(requirement: Requirement) -> Requirements {
    Requirements::default().with(requirement)
}

fn edit() -> Requirements {
    needs(Requirement::Model(Task::Agent))
}

fn classify() -> Requirements {
    needs(Requirement::Model(Task::Classification))
}

/// The one reason `requirements` are not met at the rule `a/b`, if they are
/// not.
fn why(models: &Models, requirements: &Requirements) -> Result<(), Unavailable> {
    let place = Place {
        rule: "a/b",
        language: None,
    };
    Environment::new(false, models, |_| None)
        .satisfies(&place, requirements)
        .map_err(|unmet: Vec<Unmet>| unmet[0].reason)
}

#[test]
fn what_needs_nothing_runs_and_what_nothing_serves_does_not() {
    let models = models("");

    assert_eq!(why(&models, &Requirements::default()), Ok(()));
    assert_eq!(
        why(&models, &needs(Requirement::Unserved)),
        Err(Unavailable::NoProvider)
    );
}

#[test]
fn a_program_runs_without_any_trust_step() {
    let models = models("");

    assert_eq!(
        why(&models, &needs(Requirement::Program("sh".to_owned()))),
        Ok(())
    );
}

#[test]
fn an_agent_that_edits_is_a_program_and_needs_a_binding() {
    let bound = models("");
    let unbound = Config::parse_inline("")
        .unwrap()
        .models(lighthouse_test_support::bundled().projects())
        .unwrap();

    assert_eq!(why(&bound, &edit()), Ok(()));
    assert_eq!(why(&unbound, &edit()), Err(Unavailable::NoAgentBinding));
}

#[test]
fn a_model_that_is_no_program_runs() {
    let models = models("");
    assert_eq!(why(&models, &classify()), Ok(()));
}

#[test]
fn a_budget_of_none_stops_the_models_that_cost() {
    let free = models("");
    let none = models("budget = 0\n");
    assert_eq!(why(&free, &edit()), Ok(()));
    assert_eq!(why(&none, &edit()), Err(Unavailable::NoBudget));
    assert_eq!(
        why(&none, &classify()),
        Ok(()),
        "a model that costs nothing needs no budget"
    );
}

#[test]
fn an_engine_runs_a_program_without_any_trust_step() {
    let dir = project("TODO\n");

    // The sandbox is off, so availability does not depend on it working here.
    let engine = engine(&dir, "[sandbox]\nenabled = false\n");

    let place = Place {
        rule: "a/b",
        language: None,
    };
    assert_eq!(
        engine
            .environment()
            .satisfies(&place, &needs(Requirement::Program("sh".to_owned()))),
        Ok(())
    );
}

#[test]
fn a_rule_whose_own_route_cannot_classify_falls_back_to_the_models_of_the_project() {
    let fallen = models("[rules.\"a/b\"]\nlevel = \"warn\"\nclassification = \"nowhere/m\"\n");
    let alone =
        Config::parse_inline("[rules.\"a/b\"]\nlevel = \"warn\"\nclassification = \"nowhere/m\"\n")
            .unwrap()
            .models(lighthouse_test_support::bundled().projects())
            .unwrap();

    assert_eq!(
        why(&fallen, &classify()),
        Ok(()),
        "a run takes the project's model when the rule's own abstains"
    );
    assert_eq!(why(&alone, &classify()), Err(Unavailable::NoProvider));
}
