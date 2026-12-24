//! `function.flow`, and `design/dispatcher` and `design/flat-dispatch` over it.

use lighthouse_model::ucm::{Condition, Flow, FlowKind, FlowKind::*, Then};
use serde_json::json;

use crate::{function_attributes::flagged, support::World};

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
    let early = Flow {
        then: Some(Then::Return),
        ..at(If, 1)
    };
    let logic = Flow {
        operators: 2,
        ..at(Logic, 2)
    };
    let checked = Flow {
        then: Some(Then::Call),
        to: Some("testing::T::Fatal".to_owned()),
        condition: Some(Condition::Value),
        ..at(If, 0)
    };
    let thrown = Flow {
        then: Some(Then::Throw),
        to: Some("m::Broken#type".to_owned()),
        ..at(ElseIf, 0)
    };
    let flow = [switch, early, at(ElseIf, 0), logic, checked, thrown];
    // Every key, whatever the provider left out: a condition is `comparison`
    // unless it tests a value, and `to` names nothing without a name.
    let item = |kind: &str,
                nesting: u32,
                arms: u32,
                operators: u32,
                returning: bool,
                then: &str,
                name: &str,
                qualified: &str,
                condition: &str| {
        format!(
            "{{'kind': '{kind}', 'nesting': {nesting}, 'arms': {arms}, 'operators': {operators}, 'returning': {returning}, 'then': '{then}', 'to': {{'name': '{name}', 'qualified_name': '{qualified}'}}, 'condition': '{condition}'}}"
        )
    };
    let expected = format!(
        "object.flow == [{}]",
        [
            item("switch", 0, 3, 0, true, "", "", "", ""),
            item("if", 1, 0, 0, false, "return", "", "", "comparison"),
            item("else-if", 0, 0, 0, false, "", "", "", "comparison"),
            item("logic", 2, 0, 2, false, "", "", "", ""),
            item(
                "if",
                0,
                0,
                0,
                false,
                "call",
                "Fatal",
                "testing::T::Fatal",
                "value"
            ),
            item(
                "else-if",
                0,
                0,
                0,
                false,
                "throw",
                "Broken",
                "m::Broken",
                "comparison"
            ),
        ]
        .join(", ")
    );

    assert!(holds(&expected, 3, 1, &flow));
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
    assert!(dispatcher(1, &[table.clone(), at(Logic, 1)]));
    assert!(!dispatcher(2, std::slice::from_ref(&table)));
    assert!(!dispatcher(
        1,
        &[Flow {
            returning: false,
            ..table.clone()
        }]
    ));
    assert!(!dispatcher(1, &[at(If, 0), table.clone()]));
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
fn flat_dispatch_is_one_top_level_switch_nested_at_most_two_levels_among_early_exits() {
    let flat = |nesting, flow: &[Flow]| holds("object.flat_dispatch", nesting, 1, flow);
    let arms = [at(Switch, 0), at(If, 1), at(Logic, 1), at(Loop, 2)];
    assert!(flat(2, &arms));
    assert!(!flat(3, &arms));
    assert!(!flat(0, &[at(If, 0), at(Switch, 0)]));
    assert!(!flat(0, &[at(Switch, 0), at(Loop, 0)]));
    assert!(!flat(0, &[at(Switch, 0), at(Switch, 0)]));
    assert!(!flat(0, &[at(If, 1)]));
    let guard = Flow {
        then: Some(Then::Return),
        ..at(If, 0)
    };
    assert!(flat(0, &[guard.clone(), at(Switch, 0), guard.clone()]));
    assert!(!flat(0, &[guard.clone(), at(If, 0), at(Switch, 0)]));
    assert!(!flat(0, &[guard]));
    let call = Flow {
        then: Some(Then::Call),
        ..at(If, 0)
    };
    assert!(!flat(0, &[call, at(Switch, 0)]));
}
