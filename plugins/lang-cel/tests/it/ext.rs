//! The libraries of the plugin, against their upstream documentation: cel-go's
//! `ext.Regex()` (the README examples of its `regex` section), the list
//! functions of the Kubernetes CEL library, and cel-go's bindings.

use std::sync::{Arc, OnceLock};

use cel::{Context, Env, Value};
use lang_cel::Cel;
use lighthouse_plugin::Registry;

/// The standard environment with every library of the plugin registered.
pub(crate) fn environment() -> Arc<Env> {
    static ENV: OnceLock<Arc<Env>> = OnceLock::new();
    ENV.get_or_init(|| {
        let mut registry = Registry::default();
        registry.register(&Cel::new()).unwrap();
        let mut env = lighthouse_spec::base().unwrap();
        for library in registry.cel().libraries() {
            library.register(&mut env).unwrap();
        }
        Arc::new(env)
    })
    .clone()
}

fn eval(source: &str) -> Result<Value, String> {
    let env = environment();
    env.compile(source)
        .map_err(|e| e.to_string())?
        .execute(&Context::with_env(env))
        .map_err(|e| e.to_string())
}

fn is(source: &str, expected: &str) {
    assert_eq!(eval(source), eval(expected), "{source}");
}

fn fails(source: &str, why: &str) {
    let error = eval(source).unwrap_err();
    assert!(error.contains(why), "{source}: {error}");
}

#[test]
fn regex_replace_replaces_every_match_or_the_first_count_of_them() {
    is(
        "regex.replace('hello world hello', 'hello', 'hi')",
        "'hi world hi'",
    );
    is("regex.replace('banana', 'a', 'x', 0)", "'banana'");
    is("regex.replace('banana', 'a', 'x', 1)", "'bxnana'");
    is("regex.replace('banana', 'a', 'x', 2)", "'bxnxna'");
    is("regex.replace('banana', 'a', 'x', -12)", "'bxnxnx'");
}

#[test]
fn regex_replace_refers_to_groups_as_backslash_digits() {
    is(
        "regex.replace('foo bar', '(fo)o (ba)r', '\\\\2 \\\\1')",
        "'ba fo'",
    );
    is("regex.replace('abc', 'b', '[\\\\0]')", "'a[b]c'");
    is("regex.replace('a.b', '\\\\.', '\\\\\\\\')", "'a\\\\b'");
}

#[test]
fn regex_replace_refuses_a_bad_replacement_or_pattern() {
    fails(
        "regex.replace('test', '(.)', '$2')",
        "invalid replace string",
    );
    fails("regex.replace('test', '(.)', '\\\\2')", "no group 2");
    fails(
        "regex.replace('id=123', 'id=(?P<value>\\\\d+)', 'value: \\\\values')",
        "invalid replace string",
    );
    fails(
        "regex.replace('foo bar', '(', '$2 $1')",
        "invalid regex string",
    );
}

#[test]
fn regex_extract_is_the_first_match_as_an_optional() {
    is(
        "regex.extract('hello world', 'hello(.*)')",
        "optional.of(' world')",
    );
    is(
        "regex.extract('item-A, item-B', 'item-(\\\\w+)')",
        "optional.of('A')",
    );
    is("regex.extract('HELLO', 'hello')", "optional.none()");
    is("regex.extract('abc', 'b')", "optional.of('b')");
    fails(
        "regex.extract('testuser@testdomain', '(.*)@([^.]*)')",
        "multiple capture groups",
    );
}

#[test]
fn regex_matches_is_whether_the_pattern_matches_anywhere() {
    is("regex.matches('item-A', 'item-[A-Z]')", "true");
    is("regex.matches('item-A', '^[A-Z]')", "false");
    fails("regex.matches('a', '(')", "invalid regex string");
}

#[test]
fn regex_extract_all_lists_every_match() {
    is(
        "regex.extractAll('id:123, id:456', 'id:\\\\d+')",
        "['id:123', 'id:456']",
    );
    is("regex.extractAll('id:123, id:456', 'assa')", "[]");
    is("regex.extractAll('a1 b22', '[a-z](\\\\d+)')", "['1', '22']");
    fails(
        "regex.extractAll('testuser@testdomain', '(.*)@([^.]*)')",
        "multiple capture groups",
    );
}

#[test]
fn a_list_knows_the_index_of_an_element() {
    is("['a', 'b', 'a'].indexOf('a')", "0");
    is("['a', 'b', 'a'].lastIndexOf('a')", "2");
    is("['a', 'b'].indexOf('z')", "-1");
    is("['a', 'b'].lastIndexOf('z')", "-1");
    is("[1, 2, 3].indexOf(2.0)", "1");
    is("[].indexOf(1)", "-1");
}

#[test]
fn a_list_adds_up_its_numbers() {
    is("[1, 3].sum()", "4");
    is("[1.0, 3.5].sum()", "4.5");
    is("[1u, 3u].sum()", "4u");
    is("[duration('1s'), duration('2s')].sum()", "duration('3s')");
    is("[].sum()", "0");
    fails("[1, 2.0].sum()", "add");
    fails("['a', 'b'].sum()", "Unexpected type");
    fails("[9223372036854775807, 1].sum()", "Overflow");
}

#[test]
fn the_string_indexof_is_still_the_strings_one() {
    is("'tacocat'.indexOf('cat')", "4");
}

#[test]
fn cel_bind_names_a_value_computed_once() {
    is("cel.bind(a, 'hello', a + ', ' + a)", "'hello, hello'");
    is("cel.bind(a, 1, cel.bind(b, a + 1, a + b))", "3");
    is("cel.bind(a, [1, 2], a.map(x, x * 2))", "[2, 4]");
    is("[1, 2].map(x, cel.bind(y, x + 1, y * y))", "[4, 9]");
    is("cel.bind(a, 1, cel.bind(a, 2, a))", "2");
}

#[test]
fn matches() {
    is("glob.matches('app/http', 'app/*')", "true");
    is("glob.matches('app/http/x', 'app/*')", "false");
    is("glob.matches('app', 'app/**')", "true");
    is("glob.matches('app::http::x', 'app/**')", "true");
    is("glob.matches('web/app', 'app/**')", "false");
}

#[test]
fn matches_does_not_backtrack_on_a_run_of_double_stars() {
    let path = ["a"; 40].join("/") + "/z";
    let pattern = ["**"; 30].join("/") + "/b";
    let started = std::time::Instant::now();
    is(&format!("glob.matches('{path}', '{pattern}')"), "false");
    assert!(started.elapsed().as_secs() < 2, "{:?}", started.elapsed());
}

#[test]
fn graph_reach_follows_the_uses_within_the_depth() {
    is("graph.reach([[1], [2], []], [0], 1)", "[0, 1]");
    is("graph.reach([[1], [2], []], [0], 2)", "[0, 1, 2]");
    is("graph.reach([[1], [2], []], [0], 0)", "[0]");
    is("graph.reach([[1], [2], []], [2, 0], 0)", "[0, 2]");
    is("graph.reach([[1], [2], []], [], 5)", "[]");
    // Distinct and ascending, whatever the order of the uses and the starts.
    is("graph.reach([[2, 1, 1], [2], []], [0, 0], 1)", "[0, 1, 2]");
}

#[test]
fn graph_dominated_lists_what_only_the_given_names_lead_to() {
    is(
        "graph.dominated([['a', 'b'], ['b', 'c'], ['a', 'd'], ['e', 'd']], ['a'])",
        "['b', 'c']",
    );
    is(
        "graph.dominated([['a', 'c'], ['b', 'c']], ['a', 'b'])",
        "['c']",
    );
    is("graph.dominated([['a', 'c'], ['b', 'c']], ['a'])", "[]");
    is(
        "graph.dominated([['a', 'b'], ['b', 'c'], ['c', 'b']], ['a'])",
        "['b', 'c']",
    );
    is("graph.dominated([['b', 'c'], ['c', 'b']], ['a'])", "[]");
    // A ring nothing enters leads to `c` from outside what `a` reaches.
    is(
        "graph.dominated([['a', 'c'], ['p', 'c'], ['p', 'q'], ['q', 'p']], ['a'])",
        "[]",
    );
    is("graph.dominated([], ['a'])", "[]");
    fails("graph.dominated([['a']], [])", "an edge is two names");
}

#[test]
fn graph_scc_lists_the_cycles_ordered_by_their_first_index() {
    // The documented example: 0 and 1 use each other, 2 uses itself.
    is("graph.scc([[1], [0], [2], []])", "[[0, 1], [2]]");
    // Two cycles, found in the reverse order of their indexes.
    is("graph.scc([[], [2], [1], [4], [3]])", "[[1, 2], [3, 4]]");
    // A longer cycle with a tail into it and out of it.
    is("graph.scc([[1], [2], [3, 4], [1], []])", "[[1, 2, 3]]");
}

#[test]
fn graph_scc_finds_no_cycle_in_an_empty_or_acyclic_graph() {
    is("graph.scc([])", "[]");
    is("graph.scc([[1, 2], [2], []])", "[]");
}

#[test]
fn graph_scc_counts_a_use_of_itself_as_a_cycle_of_one() {
    is("graph.scc([[], [1]])", "[[1]]");
    // In a cycle already, the self-use adds nothing.
    is("graph.scc([[0, 1], [0]])", "[[0, 1]]");
}

#[test]
fn graph_scc_ignores_repeated_uses() {
    is("graph.scc([[1, 1, 1], [0, 0]])", "[[0, 1]]");
    is("graph.scc([[1, 1], []])", "[]");
}

#[test]
fn graph_scc_fails_on_an_index_outside_the_list() {
    fails("graph.scc([[2], []])", "outside");
    fails("graph.scc([[-1]])", "outside");
}

#[test]
fn graph_reach_survives_a_cycle() {
    is("graph.reach([[1], [0, 2], []], [0], 100)", "[0, 1, 2]");
    is("graph.reach([[0]], [0], 3)", "[0]");
}

#[test]
fn graph_reach_does_not_expand_an_index_first_reached_at_the_depth() {
    // Index 1 is reached in one step and is not expanded: its use, out of the
    // list, is never read.
    is("graph.reach([[1], [7]], [0], 1)", "[0, 1]");
    fails("graph.reach([[1], [7]], [0], 2)", "outside");
}

#[test]
fn graph_reach_is_the_depth_fold_of_one_step() {
    let uses: [&[usize]; 7] = [&[1, 3], &[2], &[4], &[4], &[5], &[0], &[]];
    let mut reached = std::collections::BTreeSet::from([0_usize]);
    for depth in 0..9 {
        let expected = format!(
            "[{}]",
            reached
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        );
        let source = "[[1, 3], [2], [4], [4], [5], [0], []]";
        is(&format!("graph.reach({source}, [0], {depth})"), &expected);
        reached = reached
            .iter()
            .flat_map(|&at| std::iter::once(at).chain(uses[at].iter().copied()))
            .collect();
    }
}

#[test]
fn graph_reach_refuses_what_the_slice_form_refuses() {
    fails("graph.reach([[]], [1], 0)", "outside");
    fails("graph.reach([[]], [-1], 1)", "outside");
    fails("graph.reach([[]], [0], -1)", "negative");
    fails("graph.reach([['a']], [0], 1)", "holds ints");
}
