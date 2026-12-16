//! A sandbox that cannot be had, in a test binary of its own: the simulation
//! is process-wide.

use lighthouse_engine::{Environment, Place};
use lighthouse_model::{
    Unavailable,
    ucm::{Requirement, Requirements, Unmet},
};
use lighthouse_process::{Simulation, simulate_unavailable};
use lighthouse_spec::Config;

fn program() -> Requirements {
    Requirements::default().with(Requirement::Program("sh".to_owned()))
}

#[test]
fn a_program_does_not_run_where_the_sandbox_it_is_asked_for_does_not_work() {
    let _gone: Simulation = simulate_unavailable("no backend here");
    let models = Config::parse_inline("")
        .unwrap()
        .models(lighthouse_test_support::bundled().projects())
        .unwrap();
    let place = Place {
        rule: "a/b",
        language: None,
    };

    assert_eq!(
        Environment::new(true, &models, |_| None).satisfies(&place, &program()),
        Err(vec![Unmet {
            requirement: Requirement::Program("sh".to_owned()),
            reason: Unavailable::NoSandbox,
        }])
    );
    assert_eq!(
        Environment::new(false, &models, |_| None).satisfies(&place, &program()),
        Ok(()),
        "a project that turned the sandbox off does not need it"
    );
}
