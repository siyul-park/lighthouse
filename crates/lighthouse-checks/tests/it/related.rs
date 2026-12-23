//! The nodes related to the node of a check are nodes like it: their
//! relations, at any depth, and the attributes of other files.

use std::collections::BTreeMap;

use lighthouse_checks::Checks;
use lighthouse_model::ucm::{ReferenceKind, SymbolKind};
use lighthouse_spec::Catalog;
use serde_json::json;

use crate::{
    func_attributes::flagged,
    rules::{found, local},
    support::{Subject, World},
};

/// A call chain `entry -> caller -> used`, with a type whose method `used`
/// is.
fn world() -> World {
    let mut w = World::default();
    let used = w.func("m", "used", "m/a.ucm");
    let caller = w.func("m", "caller", "m/a.ucm");
    let entry = w.func("m", "entry", "m/a.ucm");
    w.edge(ReferenceKind::Call, &caller, &used);
    w.edge(ReferenceKind::Call, &entry, &caller);
    w
}

fn names(w: &World, condition: &str) -> Vec<String> {
    let plugin = local(
        "symbol",
        &format!("select: function\nwhere: \"{condition}\"\nmessage: '{{{{ object.name }}}}'"),
    )
    .unwrap();
    w.names(&found(&plugin, w))
}

#[test]
fn a_caller_has_its_callers_the_node_two_hops_away_is_read() {
    let w = world();

    assert_eq!(
        names(&w, "object.callers.exists(c, c.callers.size() > 0)"),
        ["used"]
    );
    assert_eq!(
        names(
            &w,
            "object.callers.exists(c, c.callers.exists(d, d.name == 'entry'))"
        ),
        ["used"]
    );
}

#[test]
fn what_a_member_is_called_by_is_read_through_the_type() {
    let mut w = World::default();
    let ty = w.symbol("m", "Type", SymbolKind::Type, "m/a.ucm");
    let method = w.member(&ty, "run", SymbolKind::Method, "m/a.ucm");
    let user = w.func("m", "user", "m/a.ucm");
    w.edge(ReferenceKind::Call, &user, &method);
    let plugin = local(
        "symbol",
        "select: symbol\nwhere: \"object.members.exists(m, m.callers.exists(u, u.name == 'user'))\"\nmessage: '{{ object.name }}'",
    )
    .unwrap();

    assert_eq!(w.names(&found(&plugin, &w)), ["Type"]);
}

#[test]
fn a_call_cycle_read_two_hops_deep_ends() {
    let mut w = World::default();
    let a = w.func("m", "a", "m/a.ucm");
    let b = w.func("m", "b", "m/a.ucm");
    w.edge(ReferenceKind::Call, &a, &b);
    w.edge(ReferenceKind::Call, &b, &a);

    assert_eq!(
        names(
            &w,
            "object.callers.exists(c, c.callers.exists(d, d.name == object.name))"
        ),
        ["a", "b"]
    );
}

#[test]
fn the_homonyms_of_an_exported_type_are_the_exported_types_of_its_name_outside_tests() {
    let mut w = World::default();
    let mut declared = |module: &str, file: &str| {
        let file = format!("{module}/{file}.ucm");
        w.symbol(module, "T", SymbolKind::Type, &file)
    };
    declared("asked", "t");
    declared("exported", "t");
    let private = declared("private", "t");
    declared("tested", "t_test");
    declared("generated", "t");
    w.private(&private);
    w.files.insert("generated/t.ucm".to_owned(), true);

    // The file of each symbol for which `condition` holds.
    let files = |condition: &str| -> Vec<String> {
        flagged(&w, "symbol", condition, &json!({}))
            .into_iter()
            .map(|(file, _)| file)
            .collect()
    };
    assert_eq!(
        files(
            "object.homonyms.map(h, [h.id, h.generated]) == [['exported::T#type', false], ['generated::T#type', true]]"
        ),
        ["asked/t.ucm"]
    );
    assert_eq!(
        files("object.file == 'private/t.ucm' && object.homonyms == []"),
        ["private/t.ucm"]
    );
}

#[test]
fn a_read_nine_hops_deep_is_refused_when_the_rule_loads() {
    let mut read = "x.name == ''".to_owned();
    for hop in (1..=9).rev() {
        let (outer, inner) = (hop - 1, hop);
        let from = if outer == 0 {
            "object".to_owned()
        } else {
            format!("c{outer}")
        };
        read = format!("{from}.callers.exists(c{inner}, {read})")
            .replace("x.name", &format!("c{inner}.name"));
    }
    let error = local(
        "symbol",
        &format!("select: function\nwhere: \"{read}\"\nmessage: m"),
    )
    .map(|_| ())
    .unwrap_err();

    assert!(error.contains("9 deep; at most 8"), "{error}");
}

#[test]
fn the_func_of_a_related_node_holds_its_relations() {
    let mut w = World::default();
    let f = w.func("m", "f", "m/a.ucm");
    let g = w.func("m", "g", "m/a.ucm");
    let h = w.func("m", "h", "m/a.ucm");
    w.private(&h);
    w.edge(ReferenceKind::Call, &f, &g);
    w.edge(ReferenceKind::Call, &g, &h);

    assert_eq!(
        names(
            &w,
            "object.callees.exists(c, size(c.func.sole_callees) > 0)"
        ),
        ["f"]
    );
}

/// A catalog with the symbol attribute `local/weight` whose value is
/// `expression`, and a probe over functions that judges with `condition`.
fn weighed(expression: &str, condition: &str) -> Result<(Catalog, Checks), String> {
    let attribute = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/weight\nspec:\n  subject: symbol\n  field: weight\n  description: A weight.\n  value:\n    type: cel\n    expression: \"{expression}\"\n"
    );
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: \"{condition}\"\n    message: '{{{{ object.name }}}}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let local = Catalog::from_local(
        BTreeMap::from([
            ("weight.yaml".to_owned(), attribute),
            ("probe.yaml".to_owned(), rule),
        ]),
        &lighthouse_test_support::cel(),
    )
    .map_err(|e| e.to_string())?;
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local)
        .map_err(|e| e.to_string())?;
    let catalog =
        Catalog::overlay(lighthouse_test_support::bundled(), &local).map_err(|e| e.to_string())?;
    Ok((catalog, checks))
}

#[test]
fn a_related_node_has_the_attributes_of_the_file_it_is_in() {
    let mut w = World::default();
    let used = w.func("m", "used", "m/a.ucm");
    let caller = w.func("n", "caller", "n/b.ucm");
    w.edge(ReferenceKind::Call, &caller, &used);
    let (catalog, checks) = weighed(
        "object.name.size()",
        "object.callers.exists(c, c.weight == 6)",
    )
    .unwrap();
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };

    let found = w
        .try_diagnose_with(&catalog, &subject, "local/probe", json!({}))
        .unwrap();

    assert_eq!(
        found.into_iter().map(|d| d.message).collect::<Vec<_>>(),
        ["used"]
    );
}

#[test]
fn an_attribute_that_reads_itself_through_related_nodes_is_refused_when_it_loads() {
    let error = weighed("object.callers.map(c, c.weight).size()", "true")
        .map(|_| ())
        .unwrap_err();

    assert!(error.contains("reads itself"), "{error}");
}
