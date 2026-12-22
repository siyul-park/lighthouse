//! The natives of the host: each one is documented, versioned and shaped, and
//! the set of them is the one a reviewer approved; a new native is a new line
//! of the snapshot.

use std::collections::BTreeSet;

/// The natives the host builds: the others are stated by the providers.
fn host() -> Vec<lighthouse_spec::Native> {
    natives()
        .into_iter()
        .filter(|n| n.by == lighthouse_spec::Observer::Host)
        .collect()
}

fn natives() -> Vec<lighthouse_spec::Native> {
    lighthouse_test_support::cel().natives().to_vec()
}

#[test]
fn a_native_has_a_description_a_citation_a_schema_and_a_version() {
    for native in natives() {
        let name = format!("{}.{}", native.subject.name(), native.field);
        assert!(!native.description.trim().is_empty(), "{name}: description");
        assert!(!native.citation.trim().is_empty(), "{name}: citation");
        assert!(native.version >= 1, "{name}: version");
        assert!(
            ["type", "$ref", "oneOf"]
                .iter()
                .any(|key| native.schema.get(key).is_some()),
            "{name}: its schema states a type, a reference or alternatives"
        );
        assert!(
            native
                .field
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{name}: snake_case"
        );
    }
}

#[test]
fn no_two_natives_of_one_subject_share_a_field() {
    let natives = natives();
    let keys: BTreeSet<_> = natives
        .iter()
        .map(|n| (n.subject, n.field.clone()))
        .collect();
    assert_eq!(keys.len(), natives.len());
}

#[test]
fn the_natives_are_the_ones_approved() {
    let rows: Vec<String> = natives()
        .iter()
        .map(|n| {
            format!(
                "{}.{} v{} {}",
                n.subject.name(),
                n.field,
                n.version,
                n.schema
            )
        })
        .collect();
    insta::assert_snapshot!(rows.join("\n"));
}

/// The citation of a native that does not meet the criteria of where a value
/// belongs.
const PENDING: &str = "none yet: does not meet `Where a value belongs` (docs/rule-pipeline.md)";

/// The natives that carry [`PENDING`]; a row leaves the list with its fix.
const FAILING: [&str; 27] = [
    "comment.banner",
    "event.detail",
    "event.kind",
    "file.inline_bodies",
    "file.line_widths",
    "file.pair",
    "function.branches",
    "function.manual_assertions",
    "module.parent",
    "module.types",
    "symbol.built",
    "symbol.configures",
    "symbol.constructor_named",
    "symbol.envy",
    "symbol.file_uses",
    "symbol.homonyms",
    "symbol.metrics",
    "symbol.module_forms",
    "symbol.owned",
    "symbol.param_structs",
    "symbol.placement",
    "symbol.receiver_affinity",
    "symbol.role",
    "symbol.split",
    "symbol.test_role",
    "symbol.tests",
    "symbol.unit",
];

/// The natives kept although CEL computes them, each with its measurement.
const MEASURED: [&str; 0] = [];

/// The fields that are identity, position or layout.
const PLACES: [&str; 13] = [
    "id",
    "qualified_name",
    "file",
    "path",
    "line",
    "col",
    "pos",
    "end_line",
    "end_col",
    "span",
    "gap",
    "blank",
    "directives",
];

fn keys(of: impl Fn(&lighthouse_spec::Native) -> bool) -> Vec<String> {
    let mut found: Vec<String> = natives()
        .iter()
        .filter(|n| of(n))
        .map(|n| format!("{}.{}", n.subject.name(), n.field))
        .collect();
    found.sort();
    found
}

#[test]
fn only_identity_position_and_own_objects_are_defined_by_lighthouse() {
    let found = keys(|n| {
        n.citation.starts_with("Lighthouse")
            && !matches!(n.subject.name(), "rule" | "directive")
            && !PLACES.contains(&n.field.as_str())
    });

    assert_eq!(found, Vec::<String>::new());
}

#[test]
fn the_natives_that_fail_the_criteria_are_the_listed_ones() {
    assert_eq!(keys(|n| n.citation == PENDING), FAILING);
}

#[test]
fn the_natives_kept_for_their_cost_are_the_listed_ones() {
    assert_eq!(keys(|n| n.measured.is_some()), MEASURED);
}

/// What one rule of each subject reports of the natives of the fixture: the
/// rule has one evidence key per native of its subject.
mod fixture {
    use std::collections::BTreeMap;

    use lighthouse_checks::Checks;
    use lighthouse_spec::Catalog;
    use serde_json::{Value, json};

    use crate::support::{Subject, World};

    const EXAMPLES: &str = "  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";

    /// The subjects a rule can select, with what its scope names.
    const SELECTS: [(&str, &str); 10] = [
        ("symbol", "file"),
        ("function", "file"),
        ("test", "test"),
        ("file", "file"),
        ("module", "module"),
        ("comment", "file"),
        ("directive", "file"),
        ("reference", "reference"),
        ("event", "file"),
        ("rule", "rule"),
    ];

    fn rule(select: &str, scope: &str, fields: &[String]) -> String {
        // The directives of a file are read of the file, by a rule that judges
        // them.
        let mut evidence: String = fields
            .iter()
            .filter(|f| !(select == "file" && *f == "directives"))
            .map(|f| format!("      {f}: \"has(object.{f}) ? object.{f} : null\"\n"))
            .collect();
        if select == "directive" {
            evidence.push_str("      file_directives: request.file.directives\n");
        }
        if select == "test" {
            evidence.push_str("      owned_of_test: object.owned\n");
        }
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{select}\nspec:\n  title: Natives of {select}\n  context: A check.\n  scope: {{ subject: {scope}, tests: include }}\n  requirement: A check MUST hold.\n  severity: warn\n  check:\n    type: cel\n    select: {select}\n    where: 'true'\n    message: found\n    evidence:\n{evidence}{EXAMPLES}"
        )
    }

    /// `{ "<subject>.<field>": value }` as the rules of the subjects report
    /// them over `world`: the first value that is not null.
    pub fn values(world: &World) -> BTreeMap<String, Value> {
        let natives = crate::natives::host();
        let files: BTreeMap<String, String> = SELECTS
            .iter()
            .map(|(select, scope)| {
                let fields: Vec<String> = natives
                    .iter()
                    .filter(|n| n.subject.name() == *select)
                    .map(|n| n.field.clone())
                    .collect();
                (format!("{select}.yaml"), rule(select, scope, &fields))
            })
            .collect();
        let catalog = Catalog::from_local(files, &lighthouse_test_support::cel()).unwrap();
        let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &catalog).unwrap();
        let checks =
            Checks::new(&lighthouse_test_support::composition(), "local", &catalog).unwrap();
        let subject = Subject {
            plugin: &checks,
            id: "local",
        };
        let ids: Vec<String> = SELECTS.iter().map(|(s, _)| format!("local/{s}")).collect();
        let rules: Vec<(&Subject, &str)> = ids.iter().map(|id| (&subject, id.as_str())).collect();
        let run = world
            .try_run(&catalog, &rules, json!({}))
            .unwrap_or_else(|e| panic!("{e}"));
        let mut found: BTreeMap<String, Value> = BTreeMap::new();
        for diagnostic in &run.diagnostics {
            let Some(select) = diagnostic.rule_id.strip_prefix("local/") else {
                continue;
            };
            for (field, value) in diagnostic.evidence.as_object().into_iter().flatten() {
                let key = match field.as_str() {
                    "file_directives" => "file.directives".to_owned(),
                    "owned_of_test" => "symbol.owned".to_owned(),
                    _ => format!("{select}.{field}"),
                };
                let slot = found.entry(key).or_insert(Value::Null);
                if slot.is_null() {
                    *slot = value.clone();
                }
            }
        }
        found
    }
}

/// A project with a module, its test module, a type with a method, an
/// interface it implements, functions that call each other, a test, an
/// import, a comment and a directive.
fn world() -> crate::support::World {
    use lighthouse_model::ucm::{ReferenceKind, SymbolKind};

    let mut w = crate::support::World::default();
    w.module("m", Some("m"), None);
    w.module("m[test]", Some("m[test]"), Some("m"));
    let store = w.symbol("m", "Store", SymbolKind::Type, "m/a.ucm");
    let sink = w.symbol("m", "Sink", SymbolKind::Interface, "m/a.ucm");
    let put = w.member(&store, "Put", SymbolKind::Method, "m/a.ucm");
    let run = w.func("m", "Run", "m/a.ucm");
    let helper = w.func("m", "helper", "m/b.ucm");
    w.private(&helper);
    w.edge(ReferenceKind::Call, &run, &helper);
    w.edge(ReferenceKind::Call, &run, &put);
    w.implements(&store, &sink);
    let test = w.symbol("m[test]", "TestRun", SymbolKind::Test, "m/a_test.ucm");
    w.edge(ReferenceKind::Call, &test, &run);
    w.test_case(&test, &[&run]);
    let wrapper = w.func("m", "wrapper", "m/b.ucm");
    w.forward(&wrapper, &run);
    w.summaries
        .iter_mut()
        .find(|s| s.symbol == run.id)
        .unwrap()
        .events
        .push(lighthouse_model::ucm::Event {
            kind: lighthouse_model::ucm::EventKind::ErrorCompare,
            span: crate::support::at(5),
            detail: Some("boom".to_owned()),
        });
    w.module("m/sub", Some("m/sub"), None);
    let deep = w.func("m/sub", "deep", "m/sub/c.ucm");
    w.edge(ReferenceKind::Call, &deep, &helper);
    w.edge(ReferenceKind::Call, &run, &deep);
    w.import("m", "fmt");
    w.raw.insert(
        "rules/shout.yaml".to_owned(),
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/shout\nspec:\n  title: Shout\n".to_owned(),
    );
    w.comment("m/a.ucm", 1, "// run does things");
    w.comment(
        "m/a.ucm",
        2,
        "// lighthouse:disable-next-line local/event -- shown",
    );
    w
}

#[test]
fn every_host_native_is_asserted() {
    let values = fixture::values(&world());
    let missing: Vec<String> = host()
        .iter()
        .map(|n| format!("{}.{}", n.subject.name(), n.field))
        .filter(|key| values.get(key).is_none_or(serde_json::Value::is_null))
        .collect();
    assert!(
        missing.is_empty(),
        "not asserted by the fixture: {missing:#?}"
    );
    insta::assert_snapshot!(
        "native_values",
        serde_json::to_string_pretty(&values).unwrap()
    );
}
