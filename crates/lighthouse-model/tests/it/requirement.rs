use lighthouse_model::{
    Task,
    ucm::{Capability, Requirement, Requirements},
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
    all.extend([Requirement::Unserved]);
    all.extend(needs().iter().cloned());
    assert!(all.contains(&Requirement::Unserved));
    assert_eq!(all.iter().count(), 4);
}

#[test]
fn capabilities_only_keeps_what_a_provider_decides() {
    let only = needs().capabilities_only();

    assert_eq!(
        only.capabilities().collect::<Vec<_>>(),
        [Capability::Extent]
    );
    assert_eq!(only.iter().count(), 1);
}
