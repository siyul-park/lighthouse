//! What a run decides before it judges a file, and that the descriptor, the
//! fix run and the gate read one value of what a block needs.

use std::path::Path;

use lighthouse_engine::{Environment, Place};
use lighthouse_model::{
    Unavailable,
    ucm::{Capability, Requirement, Requirements, Unmet},
};
use lighthouse_spec::{Config, Models};

use crate::support::*;

fn models() -> Models {
    Config::parse_inline("")
        .unwrap()
        .models(lighthouse_test_support::bundled().projects())
        .unwrap()
}

#[test]
fn gate_lets_a_rule_judge_the_files_of_a_provider_that_offers_what_it_needs() {
    let dir = project("TODO\n");
    let engine = engine(&dir, "");
    let rule = Word::new("fake/todo", "TODO").requiring(Capability::Overlays);

    assert_eq!(engine.gate(&rule, "toy"), Ok(()));
}

#[test]
fn gate_names_every_capability_a_provider_lacks() {
    let dir = project("TODO\n");
    let engine = engine(&dir, "");
    let rule = Word::new("fake/todo", "TODO")
        .requiring(Capability::Extent)
        .requiring(Capability::Overlays)
        .requiring(Capability::CompleteReferences);

    assert_eq!(
        engine.gate(&rule, "toy"),
        Err(vec![
            Unmet {
                requirement: Requirement::Capability(Capability::Extent),
                reason: Unavailable::NoCapability,
            },
            Unmet {
                requirement: Requirement::Capability(Capability::CompleteReferences),
                reason: Unavailable::NoCapability,
            },
        ])
    );
}

#[test]
fn gate_refuses_a_language_no_provider_serves() {
    let dir = project("TODO\n");
    let engine = engine(&dir, "");
    let rule = Word::new("fake/todo", "TODO").requiring(Capability::Overlays);

    assert!(engine.gate(&rule, "nowhere").is_err());
}

#[test]
fn gated_is_the_capabilities_the_provider_does_not_offer_and_nothing_else() {
    let models = models();
    let offered = [Capability::Overlays];
    let environment = Environment::new(false, &models, |_| Some(offered.as_slice()));
    let place = Place {
        rule: "a/b",
        language: Some("go"),
    };
    let needs = Requirements::default()
        .with(Requirement::Capability(Capability::CompleteReferences))
        .with(Requirement::Capability(Capability::Extent))
        .with(Requirement::Capability(Capability::Overlays))
        .with(Requirement::Unserved);

    let unmet = environment.gated(&place, &needs).unwrap_err();
    assert_eq!(
        unmet
            .iter()
            .map(|u| u.requirement.clone())
            .collect::<Vec<_>>(),
        [
            Requirement::Capability(Capability::Extent),
            Requirement::Capability(Capability::CompleteReferences),
        ],
        "an unserved block is for the run to say, when it comes to it"
    );
    assert_eq!(
        environment.gated(&place, &needs.without_capabilities()),
        Ok(()),
        "what is not a capability is not the provider's to lack"
    );
}

#[test]
fn installed_asks_that_a_program_is_on_the_path() {
    let models = models();
    let place = Place {
        rule: "a/b",
        language: None,
    };
    let missing =
        Requirements::default().with(Requirement::Program("no-such-program-here".to_owned()));
    let present = Requirements::default().with(Requirement::Program("sh".to_owned()));
    let path = Requirements::default().with(Requirement::Program("/no/such/dir/tool".to_owned()));

    let environment = Environment::new(false, &models, |_| None);
    assert_eq!(
        environment.satisfies(&place, &missing),
        Ok(()),
        "the gate does not look"
    );
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("bin")).unwrap();
    std::fs::write(dir.path().join("bin/tool"), "").unwrap();
    let below = Requirements::default().with(Requirement::Program("bin/tool".to_owned()));
    let environment = environment.installed(dir.path());
    assert_eq!(environment.satisfies(&place, &below), Ok(()));
    assert!(environment.satisfies(&place, &missing).is_err());
    assert_eq!(environment.satisfies(&place, &present), Ok(()));
    assert!(
        environment.satisfies(&place, &path).is_err(),
        "a path to no file is not installed"
    );
}

#[test]
fn an_environment_meets_exactly_the_capabilities_the_provider_offers() {
    let models = models();
    let provided: [&[Capability]; 3] = [&[], &[Capability::Extent], Capability::ALL];
    for offered in provided {
        let environment = Environment::new(false, &models, |_| Some(offered));
        for capability in Capability::ALL {
            let needs = Requirements::default().with(Requirement::Capability(*capability));
            let place = Place {
                rule: "a/b",
                language: Some("go"),
            };
            assert_eq!(
                environment.satisfies(&place, &needs).is_ok(),
                offered.contains(capability),
                "{capability}"
            );
        }
    }
}

#[test]
fn a_binding_is_served_by_what_the_block_of_its_rule_says() {
    let catalog = lighthouse_test_support::bundled();
    let plan = lighthouse_engine::FixPlan::from_catalog(catalog);
    let mut checked = 0;
    for (id, binding) in plan.bindings() {
        let rule = catalog.rule(id).unwrap();
        let block = rule.primary_fix().unwrap().kind.block();
        assert_eq!(binding.server, block.served_by(), "{id}");
        checked += 1;
    }
    assert!(checked > 5, "{checked}");
}

#[test]
fn why_not() {
    let models = models();
    let place = Place {
        rule: "a/b",
        language: None,
    };
    let environment = Environment::new(false, &models, |_| None).installed(Path::new("."));
    let met = Requirements::default().with(Requirement::Program("sh".to_owned()));
    let unserved = Requirements::default().with(Requirement::Unserved);

    assert_eq!(environment.why_not(&place, &met), None);
    assert_eq!(
        environment.why_not(&place, &unserved),
        Some(Unavailable::NoProvider)
    );
}
