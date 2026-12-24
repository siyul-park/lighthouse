use lighthouse_spec::{CelCheck, Env, SubjectKind};
use serde_json::{Value, json};

use lighthouse_logic::{Reject, Ucq, translate};
use lighthouse_test_support::holds;

fn check(variables: Value, condition: &str) -> CelCheck {
    serde_json::from_value(json!({
        "variables": variables,
        "where": condition,
        "message": "m",
    }))
    .unwrap()
}

fn query(selects: &str, variables: Value, condition: &str) -> Result<Ucq, Reject> {
    let env = Env::standard().unwrap();
    let select = if selects == "file" {
        SubjectKind::File
    } else {
        SubjectKind::Symbol
    };
    translate(&env, &check(variables, condition), select)
}

fn rejected(condition: &str) -> String {
    query("symbol", json!([]), condition)
        .unwrap_err()
        .to_string()
}

#[test]
fn a_field_compared_with_an_param_is_one_conjunction() {
    let ucq = query("file", json!([]), "object.lines > params.max").unwrap();

    assert_eq!(ucq.cqs.len(), 1);
    assert!(holds(
        &ucq,
        &json!({"lines": 11}),
        (&json!(null), &Value::Null),
        &json!({"max": 10})
    ));
    assert!(!holds(
        &ucq,
        &json!({"lines": 10}),
        (&json!(null), &Value::Null),
        &json!({"max": 10})
    ));
}

#[test]
fn an_offset_moves_into_the_constant() {
    let ucq = query("symbol", json!([]), "object.n + 1 > 5").unwrap();

    assert!(holds(
        &ucq,
        &json!({"n": 5}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &ucq,
        &json!({"n": 4}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(ucq.to_string().contains("S.n > 4"), "{ucq}");
}

#[test]
fn variables_are_inlined_and_a_ternary_is_two_cases() {
    let variables = json!([
        {"name": "private", "expression": "object.visibility == 'private'"},
        {"name": "limit", "expression": "variables.private ? 3 : 9"},
    ]);
    let found = query(
        "symbol",
        variables,
        "variables.private && object.n in [1, 2]",
    )
    .unwrap();

    assert!(holds(
        &found,
        &json!({"visibility": "private", "n": 2}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &found,
        &json!({"visibility": "public", "n": 2}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &found,
        &json!({"visibility": "private", "n": 3}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

#[test]
fn a_ternary_condition_is_the_union_of_its_cases() {
    let ucq = query(
        "symbol",
        json!([]),
        "object.a ? object.n > 1 : object.n < 0",
    )
    .unwrap();

    assert_eq!(ucq.cqs.len(), 2);
    assert!(holds(
        &ucq,
        &json!({"a": true, "n": 2}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(holds(
        &ucq,
        &json!({"a": false, "n": -1}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &ucq,
        &json!({"a": false, "n": 2}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

#[test]
fn exists_filter_and_size_read_as_some_member_or_none() {
    let some = query("symbol", json!([]), "object.callers.exists(c, c.test)").unwrap();
    let filtered = query(
        "symbol",
        json!([]),
        "size(object.callers.filter(c, c.test)) > 0",
    )
    .unwrap();
    let none = query("symbol", json!([]), "size(object.callers) == 0").unwrap();
    let with = json!({"callers": [{"test": false}, {"test": true}]});
    let without = json!({"callers": [{"test": false}]});
    let empty = json!({"callers": []});

    for ucq in [&some, &filtered] {
        assert!(holds(ucq, &with, (&json!(null), &Value::Null), &json!({})));
        assert!(!holds(
            ucq,
            &without,
            (&json!(null), &Value::Null),
            &json!({})
        ));
    }
    assert!(holds(
        &none,
        &empty,
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &none,
        &with,
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

#[test]
fn bind_names_a_value_and_a_list_literal_has_a_known_size() {
    let ucq = query(
        "symbol",
        json!([{"name": "m", "expression": "object.a ? ['x'] : []"}]),
        "cel.bind(k, object.n, k > 2) && size(variables.m) > 0",
    )
    .unwrap();

    assert!(holds(
        &ucq,
        &json!({"a": true, "n": 3}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &ucq,
        &json!({"a": false, "n": 3}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &ucq,
        &json!({"a": true, "n": 2}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

#[test]
fn string_tests_and_negation_flip_the_operator() {
    let ucq = query(
        "symbol",
        json!([]),
        "!object.name.startsWith('x') && object.k != 'b'",
    )
    .unwrap();

    assert!(holds(
        &ucq,
        &json!({"name": "abc", "k": "a"}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
    assert!(!holds(
        &ucq,
        &json!({"name": "xbc", "k": "a"}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

#[test]
fn what_leaves_the_fragment_is_named() {
    assert!(rejected("object.name.lowerAscii() == 'a'").contains("lowerAscii"));
    assert!(rejected("object.a > object.b").contains("two fields"));
    assert!(rejected("object.callers.all(c, c.test)").contains("all"));
    assert!(rejected("!object.callers.exists(c, c.test)").contains("negation"));
    assert!(rejected("size(object.callers) > 1").contains("count"));
    assert!(rejected("size(object.callers) == 1").contains("count"));
    assert!(rejected("object.callers.map(c, c.n).exists(n, n > 1)").contains("comprehension"));
    assert!(rejected("variables.unknown_variable > 1").contains("unknown_variable"));
}

#[test]
fn a_missing_field_is_no_violation() {
    let ucq = query("symbol", json!([]), "object.function.metrics.fan_in > 1").unwrap();

    assert!(!holds(
        &ucq,
        &json!({"function": null}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

fn violates(ucq: &Ucq, subject: Value, params: Value) -> bool {
    holds(ucq, &subject, (&json!(null), &Value::Null), &params)
}

#[test]
fn not_exists_of_true_is_an_empty_container() {
    let ucq = query("symbol", json!([]), "!object.callers.exists(c, true)").unwrap();

    assert_eq!(ucq.cqs[0].empties.len(), 1);
    assert!(violates(&ucq, json!({"callers": []}), json!({})));
    assert!(!violates(&ucq, json!({"callers": [1]}), json!({})));
}

#[test]
fn membership_in_an_param_list_or_an_option_map() {
    let list = query("symbol", json!([]), "object.k in params.kinds").unwrap();
    let map = query("symbol", json!([]), "object.k in params.keys").unwrap();

    assert!(violates(
        &list,
        json!({"k": "a"}),
        json!({"kinds": ["a", "b"]})
    ));
    assert!(!violates(
        &list,
        json!({"k": "c"}),
        json!({"kinds": ["a", "b"]})
    ));
    assert!(violates(&map, json!({"k": "a"}), json!({"keys": {"a": 1}})));
    assert!(!violates(
        &map,
        json!({"k": "b"}),
        json!({"keys": {"a": 1}})
    ));
}

#[test]
fn a_size_is_that_of_a_list_a_map_or_a_text() {
    let none = query("symbol", json!([]), "size(object.x) == 0").unwrap();
    let some = query("symbol", json!([]), "size(object.x) > 0").unwrap();

    for (value, empty) in [
        (json!(""), true),
        (json!("ab"), false),
        (json!({}), true),
        (json!({"k": 1}), false),
        (json!([]), true),
        (json!([1]), false),
    ] {
        assert_eq!(
            violates(&none, json!({"x": value}), json!({})),
            empty,
            "{value}"
        );
        assert_eq!(
            violates(&some, json!({"x": value}), json!({})),
            !empty,
            "{value}"
        );
    }
}

#[test]
fn members_of_a_map_are_its_keys() {
    let ucq = query("symbol", json!([]), "object.m.exists(k, k == 'a')").unwrap();

    assert!(violates(&ucq, json!({"m": {"a": 1}}), json!({})));
    assert!(!violates(&ucq, json!({"m": {"b": 1}}), json!({})));
}

#[test]
fn numbers_compare_as_the_cel_compares_them() {
    let over = query("symbol", json!([]), "object.n > 2").unwrap();
    let after = query("symbol", json!([]), "object.s > 'a'").unwrap();

    assert!(violates(&over, json!({"n": 2.5}), json!({})));
    assert!(!violates(&over, json!({"n": 2.0}), json!({})));
    assert!(violates(&after, json!({"s": "b"}), json!({})));
    assert!(!violates(&after, json!({"s": 3}), json!({})));
}

#[test]
fn a_chain_of_variables_that_doubles_is_refused_past_a_cap() {
    let chain = |depth: usize| {
        let mut variables = vec![json!({"name": "v0", "expression": "object.a == 1"})];
        for at in 1..=depth {
            let name = format!("v{at}");
            let expression = format!("variables.v{} && variables.v{}", at - 1, at - 1);
            variables.push(json!({"name": name, "expression": expression}));
        }
        query(
            "symbol",
            Value::Array(variables),
            &format!("variables.v{depth}"),
        )
    };

    assert!(chain(4).is_ok());
    assert!(
        chain(10)
            .unwrap_err()
            .to_string()
            .contains("too many conditions")
    );
    assert!(
        chain(16)
            .unwrap_err()
            .to_string()
            .contains("expands too far")
    );
}

#[test]
fn a_condition_with_too_many_cases_is_refused() {
    let case = |at: usize| format!("(object.a{at} == 1 || object.a{at} == 2)");
    let all: Vec<String> = (0..13).map(case).collect();

    let found = rejected(&all.join(" && "));

    assert!(found.contains("too many cases"), "{found}");
}

#[test]
fn a_bound_value_that_is_never_read_is_refused() {
    let unused_bind = rejected("cel.bind(k, object.x.y, true)");

    assert!(unused_bind.contains("never read"), "{unused_bind}");
}

#[test]
fn arithmetic_is_only_for_a_comparison_with_a_number() {
    assert!(rejected("(object.callers + 1).exists(c, c.t)").contains("outside a comparison"));
    assert!(rejected("(object.n + 1).y == 1").contains("outside a comparison"));
    assert!(rejected("object.n + 1 == 'a'").contains("outside a comparison"));
    assert!(rejected("object.n + 9223372036854775807 + 1 > 0").contains("overflows"));
}

#[test]
fn what_is_refused_is_named_by_its_construct() {
    assert!(rejected("object.a == (object.b ? 1 : 2)").contains("ternary"));
    assert!(rejected("object.name == 'a' + object.b").contains("concatenation"));
    assert!(rejected("object.m['k'] == 1").contains("index"));
    assert!(rejected("declaration_group > 1").contains("undefined name `declaration_group`"));
    assert!(rejected("object.k in object.kinds").contains("membership in a field"));
}

#[test]
fn a_key_that_is_not_text_is_not_in_a_map() {
    let negated = query("symbol", json!([]), "!(object.k in params.keys)").unwrap();

    assert!(violates(
        &negated,
        json!({"k": 1}),
        json!({"keys": {"a": 1}})
    ));
    assert!(!violates(
        &negated,
        json!({"k": "a"}),
        json!({"keys": {"a": 1}})
    ));
}

#[test]
fn the_module_of_the_request_is_a_root_that_may_be_missing() {
    let ucq = query(
        "symbol",
        json!([]),
        "has(request.module) && request.module.test_of == '' && object.n > 1",
    )
    .unwrap();
    let held =
        |subject: Value, module: Value| holds(&ucq, &subject, (&json!(null), &module), &json!({}));

    assert_eq!(ucq.cqs.len(), 1);
    assert!(held(json!({"n": 2}), json!({"test_of": ""})));
    assert!(!held(json!({"n": 2}), json!({"test_of": "m"})));
    assert!(!held(json!({"n": 2}), json!(null)), "no module, no verdict");
    assert!(ucq.to_string().contains("present(Module)"), "{ucq}");
}

#[test]
fn a_module_that_is_not_there_is_what_not_has_asks_for() {
    let ucq = query(
        "symbol",
        json!([]),
        "!has(request.module) || request.module.test_of != ''",
    )
    .unwrap();
    let held = |module: Value| holds(&ucq, &json!({}), (&json!(null), &module), &json!({}));

    assert!(held(json!(null)));
    assert!(held(json!({"test_of": "m"})));
    assert!(!held(json!({"test_of": ""})));
}

#[test]
fn has_of_a_field_asks_whether_the_key_is_there_and_not_its_value() {
    let ucq = query("symbol", json!([]), "has(object.parent)").unwrap();
    let none = query("symbol", json!([]), "!has(object.parent)").unwrap();

    assert!(violates(&ucq, json!({"parent": null}), json!({})));
    assert!(!violates(&ucq, json!({}), json!({})));
    assert!(violates(&none, json!({}), json!({})));
    assert!(!violates(&none, json!({"parent": 1}), json!({})));
}

#[test]
fn a_module_selected_is_the_module_of_the_request() {
    let env = Env::standard().unwrap();
    let ucq = translate(
        &env,
        &check(json!([]), "request.module.path > object.path"),
        SubjectKind::Module,
    );

    assert!(ucq.is_err(), "two fields are only joined by equality");
    let one = translate(
        &env,
        &check(json!([]), "request.module.path == 'm'"),
        SubjectKind::Module,
    )
    .unwrap();
    assert!(holds(
        &one,
        &json!({"path": "m"}),
        (&json!(null), &Value::Null),
        &json!({})
    ));
}

#[test]
fn two_fields_are_joined_by_equality_and_not_ordered() {
    let same = query("symbol", json!([]), "object.a == request.file.b").unwrap();
    let held = |a: Value, b: Value| {
        holds(
            &same,
            &json!({"a": a}),
            (&json!({"b": b}), &Value::Null),
            &json!({}),
        )
    };

    assert!(held(json!(1), json!(1)));
    assert!(!held(json!(1), json!(2)));
    assert!(rejected("object.a < request.file.b").contains("ordering of two fields"));
    assert!(rejected("object.a + 1 == request.file.b").contains("two fields"));
}

#[test]
fn an_equality_and_an_inequality_of_one_pair_hold_of_no_subject() {
    let both = query(
        "symbol",
        json!([]),
        "object.a == request.file.b && object.a != request.file.b",
    )
    .unwrap();

    for (a, b) in [(1, 1), (1, 2), (2, 1)] {
        let held = holds(
            &both,
            &json!({"a": a}),
            (&json!({"b": b}), &Value::Null),
            &json!({}),
        );
        assert!(!held, "{a} {b}: {both}");
    }
}

#[test]
fn an_equality_and_an_inequality_hold_together_across_different_bindings() {
    let ucq = query(
        "symbol",
        json!([]),
        "object.items.exists(x, x.k == object.key) && object.items.exists(y, y.k != object.key)",
    )
    .unwrap();

    let held = |keys: &[i64]| {
        let items: Vec<Value> = keys.iter().map(|k| json!({"k": k})).collect();
        holds(
            &ucq,
            &json!({"key": 1, "items": items}),
            (&json!(null), &Value::Null),
            &json!({}),
        )
    };

    assert!(held(&[1, 2]), "one item is the key and another is not");
    assert!(!held(&[1, 1]), "no item differs");
    assert!(!held(&[2, 3]), "no item is the key");
}
