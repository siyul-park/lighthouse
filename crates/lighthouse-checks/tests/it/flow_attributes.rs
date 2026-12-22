//! `function.flow`, and `design/dispatcher` and `design/flat-dispatch` over it.

use lighthouse_model::ucm::{Flow, FlowKind, FlowKind::*};
use serde_json::json;

use crate::{func_attributes::flagged, support::World};

fn at(kind: FlowKind, nesting: u32) -> Flow {
    Flow::new(kind, nesting)
}

/// Whether `condition` holds of a function with this body.
fn holds(condition: &str, max_nesting: u32, top_level: u32, flow: &[Flow]) -> bool {
    let mut w = World::default();
    let f = w.func("m", "f", "m/a.ucm");
    w.summarize(&f, 1, flow);
    let summary = w.summaries.iter_mut().find(|s| s.symbol == f.id).unwrap();
    summary.max_nesting = max_nesting;
    summary.top_level = top_level;
    !flagged(&w, "function", condition, &json!({})).is_empty()
}

#[test]
fn flow_states_every_construct_with_all_it_says_of_it() {
    let switch = Flow {
        arms: 3,
        returning: true,
        ..at(Switch, 0)
    };
    let guard = Flow {
        guard: true,
        ..at(If, 1)
    };
    let logic = Flow {
        operators: 2,
        ..at(Logic, 2)
    };
    let flow = [switch, guard, at(ElseIf, 0), logic];
    let expected = "object.flow == [\
        {'kind': 'switch', 'nesting': 0, 'arms': 3, 'operators': 0, 'returning': true, 'guard': false},\
        {'kind': 'if', 'nesting': 1, 'arms': 0, 'operators': 0, 'returning': false, 'guard': true},\
        {'kind': 'else-if', 'nesting': 0, 'arms': 0, 'operators': 0, 'returning': false, 'guard': false},\
        {'kind': 'logic', 'nesting': 2, 'arms': 0, 'operators': 2, 'returning': false, 'guard': false}]";

    assert!(holds(expected, 3, 1, &flow));
    assert!(holds("object.flow == []", 0, 1, &[]));
}

#[test]
fn dispatchers_are_single_switches_whose_arms_only_return() {
    let table = Flow {
        arms: 2,
        returning: true,
        ..at(Switch, 0)
    };
    let dispatcher = |top_level, flow: &[Flow]| holds("object.dispatcher", 1, top_level, flow);
    assert!(dispatcher(1, &[table, at(Logic, 1)]));
    assert!(!dispatcher(2, &[table]));
    assert!(!dispatcher(
        1,
        &[Flow {
            returning: false,
            ..table
        }]
    ));
    assert!(!dispatcher(1, &[at(If, 0), table]));
    assert!(!dispatcher(
        1,
        &[Flow {
            nesting: 1,
            ..table
        }]
    ));
    assert!(!dispatcher(1, &[]));
}

#[test]
fn flat_dispatch_is_one_top_level_switch_nested_at_most_two_levels_among_guards() {
    let flat = |nesting, flow: &[Flow]| holds("object.flat_dispatch", nesting, 1, flow);
    let arms = [at(Switch, 0), at(If, 1), at(Logic, 1), at(Loop, 2)];
    assert!(flat(2, &arms));
    assert!(!flat(3, &arms));
    assert!(!flat(0, &[at(If, 0), at(Switch, 0)]));
    assert!(!flat(0, &[at(Switch, 0), at(Loop, 0)]));
    assert!(!flat(0, &[at(Switch, 0), at(Switch, 0)]));
    assert!(!flat(0, &[at(If, 1)]));
    let guard = Flow {
        guard: true,
        ..at(If, 0)
    };
    assert!(flat(0, &[guard, at(Switch, 0), guard]));
    assert!(!flat(0, &[guard, at(If, 0), at(Switch, 0)]));
    assert!(!flat(0, &[guard]));
}
