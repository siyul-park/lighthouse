use lighthouse_model::{
    Task, Unavailable,
    ucm::{Capability, Requirement, Requirements, Unmet},
};

fn needs() -> Requirements {
    Requirements::default()
        .with(Requirement::Capability(Capability::Extent))
        .with(Requirement::Program("gofmt".to_owned()))
        .with(Requirement::Model(Task::Agent))
        .with(Requirement::Capability(Capability::Extent))
}

#[test]
fn requirements_are_a_set_that_gives_the_first_reason_first() {
    let all: Vec<_> = needs().iter().cloned().collect();
    assert_eq!(
        all,
        [
            Requirement::Model(Task::Agent),
            Requirement::Program("gofmt".to_owned()),
            Requirement::Capability(Capability::Extent),
        ]
    );
}

#[test]
fn requirements_say_their_capabilities_and_their_program() {
    let needs = needs();
    assert_eq!(
        needs.capabilities().collect::<Vec<_>>(),
        [Capability::Extent]
    );
    assert_eq!(needs.program(), Some("gofmt"));
    assert_eq!(Requirements::default().program(), None);
}

#[test]
fn requirements_without_capabilities_keep_the_rest() {
    let rest = needs().without_capabilities();
    assert_eq!(rest.capabilities().count(), 0);
    assert!(rest.contains(&Requirement::Model(Task::Agent)));
}

#[test]
fn requirements_extend_by_union() {
    let mut all = Requirements::default();
    all.extend([Requirement::Program("sh".to_owned())]);
    all.extend(needs().iter().cloned());
    assert!(all.contains(&Requirement::Program("sh".to_owned())));
    assert_eq!(all.iter().count(), 4);
}

#[test]
fn of_capabilities_names_each_capability_once() {
    let of = Requirements::of_capabilities(&[
        Capability::Extent,
        Capability::Extent,
        Capability::Overlays,
    ]);

    assert_eq!(
        of.capabilities().collect::<Vec<_>>(),
        [Capability::Extent, Capability::Overlays]
    );
    assert_eq!(of.program(), None);
}

#[test]
fn the_first_of_the_unmet_requirements_is_the_one_shown() {
    let unmet = [
        Unmet {
            requirement: Requirement::Model(Task::Agent),
            reason: Unavailable::NoAgentBinding,
        },
        Unmet {
            requirement: Requirement::Capability(Capability::Extent),
            reason: Unavailable::NoCapability,
        },
    ];

    assert_eq!(Unmet::first_reason(&unmet), Unavailable::NoAgentBinding);
    assert_eq!(Unmet::first_capability(&unmet), Some(Capability::Extent));
    assert_eq!(Unmet::first_capability(&unmet[..1]), None);
}

#[test]
fn capability() {
    assert_eq!(
        Requirement::Capability(Capability::Extent).capability(),
        Some(Capability::Extent)
    );
    for other in [
        Requirement::Model(Task::Agent),
        Requirement::Program("gofmt".to_owned()),
    ] {
        assert_eq!(other.capability(), None);
    }
}
