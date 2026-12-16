//! What a run decides before it judges a file, and that the descriptor, the
//! fix run and the gate read one value of what a block needs.

use lighthouse_engine::{Environment, Place};
use lighthouse_model::{
    Unavailable,
    ucm::{Capability, Requirement, Requirements, Unmet},
};
use lighthouse_spec::{Config, Models};

use crate::support::*;

const LANGUAGES: [&str; 8] = [
    "go",
    "rust",
    "typescript",
    "python",
    "markdown",
    "toml",
    "yaml",
    "text",
];

fn models() -> Models {
    Config::parse_inline("")
        .unwrap()
        .models(lighthouse_test_support::bundled().projects())
        .unwrap()
}

fn capabilities(of: &Requirements) -> Vec<Capability> {
    of.capabilities().collect()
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
    let environment = environment.installed();
    assert!(environment.satisfies(&place, &missing).is_err());
    assert_eq!(environment.satisfies(&place, &present), Ok(()));
    assert_eq!(
        environment.satisfies(&place, &path),
        Ok(()),
        "a path is the project's to name, not the PATH's to find"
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
fn the_gate_and_the_descriptor_read_the_requirements_the_catalog_gives() {
    let registry = lighthouse_test_support::registry();
    let catalog = lighthouse_test_support::bundled();
    let mut compared = 0;
    for rule in catalog.rules() {
        let Some(block) = registry.rule(rule.id()) else {
            continue;
        };
        for language in LANGUAGES
            .into_iter()
            .chain(rule.languages.keys().map(String::as_str))
        {
            assert_eq!(
                block.requirements_in(language).into_owned(),
                rule.check_requirements(Some(language), None),
                "{} in {language}",
                rule.id()
            );
            compared += 1;
        }
        assert_eq!(
            capabilities(&rule.check_requirements(None, None)),
            Vec::<Capability>::new(),
            "{}: no provider is asked about a rule as a whole",
            rule.id()
        );
    }
    assert!(compared > 100, "{compared}");
}

#[test]
fn served_by_reads_who_makes_a_fix_from_what_it_needs() {
    let plan = lighthouse_engine::FixPlan::from_catalog(lighthouse_test_support::bundled());
    let serving: std::collections::BTreeSet<_> = plan
        .bindings()
        .map(|(_, binding)| format!("{:?}", binding.served_by()))
        .collect();

    assert!(serving.contains("Fixer"), "{serving:?}");
    assert!(serving.contains("Program"), "{serving:?}");
    assert!(
        !serving.contains("Agent"),
        "a model fix is the project's to list"
    );
}
