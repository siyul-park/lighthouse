//! What the fields and calls found in an expression are.

use super::*;

fn env() -> lighthouse_spec::Env {
    lighthouse_spec::Env::standard()
        .unwrap()
        .with_natives(crate::native::host())
}

fn of(source: &str) -> Needs {
    Needs::of(&env(), [source], [])
}

#[test]
fn a_selected_field_is_read() {
    let needs = of("object.owner != null");

    assert!(needs.field("owner"));
    assert!(!needs.field("callers"));
}

#[test]
fn an_optional_selection_reads_the_field() {
    let needs = of("object.?owner.orValue(null) == null");

    assert!(needs.field("owner"));
}

#[test]
fn a_string_index_reads_the_field() {
    let needs = of("object['owner'] != null && object[?'doc'].hasValue()");

    assert!(needs.field("owner"));
    assert!(needs.field("doc"));
    assert!(!needs.field("callers"));
}

#[test]
fn a_computed_index_may_read_any_field() {
    let needs = of("object[key] == 1");

    assert!(needs.field("callers"));
    assert!(needs.field("anything"));
}

#[test]
fn a_computed_index_into_the_params_reads_no_field() {
    let needs = of("params.max[object.role] > 1");

    assert!(needs.field("role"));
    assert!(!needs.field("callers"));
}

#[test]
fn a_position_in_a_list_reads_no_field() {
    let needs = of("object.callers[0] == null");

    assert!(needs.field("callers"));
    assert!(!needs.field("anything"));
}

#[test]
fn a_comprehension_reads_inside_its_range_and_body() {
    let needs = of("object.callers.exists(c, c.members.all(m, m.doc == '' && c.owner != null))");

    assert!(needs.field("callers"));
    assert!(needs.at(1).field("members") && needs.at(1).field("owner"));
    assert!(needs.at(2).field("doc"));
    assert!(!needs.field("callees") && !needs.at(1).field("callees"));
}

#[test]
fn what_is_read_behind_a_definition_is_a_hop_away() {
    let needs = of("object.params.exists(p, p.definition.doc == '') && object.kind == 'x'");

    assert!(needs.field("definition") && !needs.field("doc"));
    assert!(needs.at(1).field("doc") && !needs.at(1).field("definition"));
}

#[test]
fn the_holes_of_a_template_are_read() {
    let needs = Needs::of(
        &lighthouse_spec::Env::standard().unwrap(),
        [],
        ["{{ object.name }} is {{ object.kind }} in prose"],
    );

    assert!(needs.field("name"));
    assert!(needs.field("kind"));
    assert!(!needs.field("prose"));
}

#[test]
fn a_word_inside_a_string_or_a_longer_name_is_not_a_field() {
    let needs = of("object.test_role == 'object.owner'");

    assert!(needs.field("test_role"));
    assert!(!needs.field("owner"));
    assert!(!needs.field("role"));
}

#[test]
fn an_index_computed_from_a_size_is_a_position_not_a_field() {
    let needs = of("l[size(l) - 1].doc");
    assert!(needs.field("doc"));
    assert!(!needs.field("callers"));
}

#[test]
fn a_related_node_needs_only_what_is_read_of_the_nodes_at_its_hop() {
    let needs = of("object.metrics.lines > 3 && object.callers.exists(c, c.doc == '')");
    let one = needs.at(1);

    assert!(needs.field("metrics") && needs.field("callers"));
    assert!(!needs.field("doc"));
    assert!(one.field("doc"));
    assert!(!one.field("metrics") && !one.field("callers"));
    assert_eq!(needs.hops(), 1);
}

#[test]
fn what_a_related_node_relates_to_is_read_one_hop_further() {
    let needs =
        of("object.callers.exists(c, c.members.exists(m, m.callees.exists(d, d.doc == '')))");

    assert_eq!(needs.hops(), 3);
    assert!(needs.field("callers") && !needs.field("members"));
    assert!(needs.at(1).field("members") && !needs.at(1).field("callees"));
    assert!(needs.at(2).field("callees"));
    assert!(needs.at(3).field("doc") && !needs.at(3).field("callees"));
    assert!(!needs.at(4).field("doc"));
}

#[test]
fn the_symbols_of_the_file_are_one_hop_away_and_their_relations_two() {
    let needs = of("request.file.symbols.exists(s, s.callers.exists(c, c.name == ''))");

    assert_eq!(needs.hops(), 2);
    assert!(needs.field("symbols"));
    assert!(needs.at(1).field("callers"));
    assert!(needs.at(2).field("name"));
}

#[test]
fn a_value_whose_hop_is_not_known_is_read_at_every_hop() {
    let needs = of("variables.found.exists(c, c.doc == '')");

    assert!(needs.field("doc"));
    assert!(needs.at(1).field("doc"));
}

#[test]
fn a_key_computed_for_a_related_node_may_name_any_field_of_its_hop_only() {
    let needs = of("object.callers.exists(c, c[key] == 1)");

    assert!(!needs.field("anything"));
    assert!(needs.at(1).field("anything"));
}

#[test]
fn the_attribute_a_related_node_is_read_is_asked_for_at_its_hop() {
    let program = env()
        .compile("object.callers.exists(c, c.layout == 1) && object.layout == 2")
        .unwrap();
    let needs = Needs::natives(&env()).reading_attributed([&program], ["layout".to_owned()].into());

    assert!(needs.at(1).attributes().contains("layout"));
    assert!(needs.attributes().is_empty());
}

#[test]
fn a_key_converted_to_int_is_a_position_in_a_list() {
    let needs = of("keys.filter(k, object.items[int(k)].x == 1)");

    assert!(needs.field("x") || needs.at(1).field("x"));
    assert!(!needs.field("callers"));
}

#[test]
fn a_variable_over_a_range_is_a_position_in_a_list() {
    let needs = of("lists.range(size(l)).filter(i, l[i].x > l[i + 1].x)");

    assert!(needs.field("x"));
    assert!(!needs.field("callers"));
}

#[test]
fn a_variable_over_anything_else_may_name_a_field() {
    let needs = of("keys.filter(k, object[k] == 1)");

    assert!(needs.field("callers"));
}

#[test]
fn what_a_comprehension_runs_over_or_starts_with_is_outside_its_scope() {
    for source in [
        "keys.map(i, cel.bind(i, size(object[i]), i))",
        "keys.map(i, lists.range(size(object[i])).map(i, i))",
    ] {
        let needs = Needs::of(&lighthouse_test_support::cel(), [source], []);

        assert!(needs.field("callers"), "{source}");
    }
}

#[test]
fn a_name_bound_again_is_no_longer_the_list_of_positions_it_was() {
    let source = "cel.bind(r, lists.range(3), keys.map(r, r.map(k, object[k])))";
    let needs = Needs::of(&lighthouse_test_support::cel(), [source], []);

    assert!(needs.field("callers"));
}

#[test]
fn the_second_variable_of_a_comprehension_hides_an_outer_name() {
    let source = "lists.range(3).map(v, keys.all(i, v, object[v] == 1))";
    lighthouse_test_support::cel().compile(source).unwrap();

    let needs = Needs::of(&lighthouse_test_support::cel(), [source], []);

    assert!(needs.field("callers"));
}

#[test]
fn a_variable_over_a_filter_of_a_range_is_a_position_too() {
    let needs = of("lists.range(size(l)).filter(i, i in kept).map(i, l[i].x)");

    assert!(needs.field("x"));
    assert!(!needs.field("callers"));
}

#[test]
fn a_variable_over_a_map_of_a_range_may_name_a_field() {
    let needs = of("lists.range(3).map(i, keys[i]).map(k, object[k])");

    assert!(needs.field("callers"));
}

#[test]
fn a_number_by_its_operator_is_a_position_in_a_list() {
    for key in [
        "object.line - 1",
        "n * 2",
        "n / 2",
        "n % 2",
        "n + 1",
        "keys.indexOf(n)",
        "n > m ? 1 : 0",
    ] {
        let needs = of(&format!("object.items[{key}] == null"));

        assert!(!needs.field("callers"), "{key}");
    }
}

#[test]
fn a_key_that_may_be_a_string_may_name_any_field() {
    for key in ["a + b", "n > m ? 1 : key", "keys.first()"] {
        let needs = of(&format!("object[{key}] == null"));

        assert!(needs.field("callers"), "{key}");
    }
}

#[test]
fn a_variable_bound_to_a_number_is_a_position_until_it_is_bound_again() {
    // `cel.bind` is of the composed environment.
    let env = lighthouse_test_support::cel();
    let of = |source: &str| Needs::of(&env, [source], []);
    let bound = of("cel.bind(i, keys.indexOf(n), object.items[i])");
    let rebound = of("cel.bind(i, keys.indexOf(n), keys.filter(i, object[i] == 1))");

    assert!(!bound.field("callers"));
    assert!(rebound.field("callers"));
}

fn attributed(source: &str, fields: &[&str]) -> Needs {
    let program = lighthouse_spec::Env::standard()
        .unwrap()
        .compile(source)
        .unwrap();
    Needs::default()
        .reading_attributed([&program], fields.iter().map(|f| (*f).to_owned()).collect())
}

#[test]
fn an_attribute_field_and_what_is_read_beneath_it_are_no_fields_of_the_model() {
    let needs = attributed(
        "request.file.layout.blocks.filter(b, b.keys.size() > 0).size() > request.file.layout.places[object.name].at + object.owner.size()",
        &["layout"],
    );

    assert!(needs.field("owner") && needs.field("name"));
    for read in ["layout", "blocks", "keys", "places", "at"] {
        assert!(!needs.field(read), "{read}");
    }
    assert!(needs.request_file());
}

#[test]
fn the_module_of_the_request_is_read_as_a_node_of_its_own() {
    let needs = attributed(
        "request.module.imports.size() > 0 && object.name == ''",
        &[],
    );

    assert!(needs.request_module() && !needs.request_file());
    assert!(needs.module_field("imports") && needs.field("name"));
    assert!(
        !needs.field("imports") && !needs.module_field("name"),
        "what is read of the module is asked of the module, and of the object of the object"
    );
}

#[test]
fn a_computed_key_beneath_an_attribute_is_not_dynamic() {
    let needs = attributed(
        "request.file.layout[key] == object.conventional_method",
        &["layout", "conventional_method"],
    );

    assert!(!needs.field("anything"));
    assert!(!needs.field("conventional_method"));
}

#[test]
fn a_variable_or_a_param_named_like_an_attribute_field_is_not_one() {
    let needs = attributed("variables.layout.a == 1 && object.doc != null", &["layout"]);

    assert!(!needs.field("layout"));
    assert!(needs.field("doc"));
}

#[test]
fn without_attributes_the_same_expression_reads_its_fields_as_before() {
    let needs = attributed("request.file.layout.blocks.size() > 0", &[]);

    assert!(needs.field("layout") && needs.field("blocks"));
}

#[test]
fn the_nodes_a_relation_reaches_have_a_level_though_only_an_unknown_value_is_read_there() {
    let needs = of("object.members.exists(m, (m.callers + m.references).exists(u, u.test))");

    assert_eq!(needs.hops(), 2);
    assert!(needs.at(2).field("test"));
}

fn kind_of(source: &str) -> Option<String> {
    leading_equality(&env().compile(source).unwrap(), "object", "kind")
}

#[test]
fn a_leading_conjunct_that_names_a_value_of_a_field_is_read() {
    assert_eq!(kind_of("object.kind == 'call'"), Some("call".to_owned()));
    assert_eq!(
        kind_of("object.kind == 'call' && object.to.external"),
        Some("call".to_owned())
    );
    assert_eq!(
        kind_of("object.kind == 'import' && a && b"),
        Some("import".to_owned()),
        "the first of a chain of conjuncts"
    );
}

#[test]
fn nothing_but_a_leading_conjunct_is_read() {
    assert_eq!(kind_of("object.kind == 'call' || object.to.external"), None);
    assert_eq!(kind_of("object.to.external && object.kind == 'call'"), None);
    assert_eq!(kind_of("!(object.kind == 'call') && object.x"), None);
    assert_eq!(kind_of("object.kind != 'call'"), None);
    assert_eq!(kind_of("object.kind in ['call']"), None);
    assert_eq!(kind_of("object.name == 'call'"), None);
    assert_eq!(kind_of("object.to.kind == 'call'"), None);
    assert_eq!(kind_of("object.kind == variables.k"), None);
}
