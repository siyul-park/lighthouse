//! The natives of the call graph: what a function only forwards to, and the
//! symbols that call one another in a circle.

use lighthouse_model::ucm::ReferenceKind;

use crate::{
    rules::{found, local},
    support::World,
};

fn names(w: &World, condition: &str) -> Vec<String> {
    let plugin = local(
        "symbol",
        &format!("select: function\nwhere: \"{condition}\"\nmessage: '{{{{ object.name }}}}'"),
    )
    .unwrap();
    w.names(&found(&plugin, w))
}

#[test]
fn a_wrapper_forwards_to_the_function_its_body_only_passes_its_work_to() {
    let mut w = World::default();
    let target = w.func("m", "target", "m/a.ucm");
    let wrapper = w.func("m", "wrapper", "m/a.ucm");
    w.summarize(&wrapper, 1, &[]);
    w.edge(ReferenceKind::Call, &wrapper, &target);
    w.forward(&wrapper, &target);

    assert_eq!(
        names(
            &w,
            "object.forwards_to != null && object.forwards_to.name == 'target'"
        ),
        ["wrapper"]
    );
    assert_eq!(names(&w, "object.forwards_to == null"), ["target"]);
}

#[test]
fn two_functions_that_call_one_another_are_in_one_cycle_of_calls() {
    let mut w = World::default();
    let a = w.func("m", "a", "m/a.ucm");
    let b = w.func("m", "b", "m/a.ucm");
    let c = w.func("m", "c", "m/a.ucm");
    w.edge(ReferenceKind::Call, &a, &b);
    w.edge(ReferenceKind::Call, &b, &a);
    w.edge(ReferenceKind::Call, &c, &a);

    assert_eq!(names(&w, "object.call_cycle.size() == 2"), ["a", "b"]);
    assert_eq!(
        names(&w, "object.call_cycle.exists(i, i == object.id)"),
        ["a", "b"]
    );
    assert_eq!(names(&w, "object.call_cycle.size() == 0"), ["c"]);
}

#[test]
fn a_function_that_calls_itself_is_a_cycle_of_one() {
    let mut w = World::default();
    let own = w.func("m", "own", "m/a.ucm");
    w.func("m", "plain", "m/a.ucm");
    w.edge(ReferenceKind::Call, &own, &own);

    assert_eq!(names(&w, "object.call_cycle == [object.id]"), ["own"]);
    assert_eq!(names(&w, "object.call_cycle.size() == 0"), ["plain"]);
}
