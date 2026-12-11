//! Checks rules over synthetic projects: every selector, the message and
//! evidence expressions, and the ways a rule file can be wrong.

use std::collections::BTreeMap;

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::{EdgeKind, SymbolKind};
use lighthouse_plugin::Plugin;
use lighthouse_spec::Catalog;
use serde_json::json;

/// A local decision `local/probe` over `scope` with the CEL check `check`: the
/// lines of its `select`, `where`, `message` and `evidence`.
pub(crate) fn local(scope: &str, check: &str) -> Result<Checks, String> {
    scoped(&format!("{{ subject: {scope}, tests: include }}"), check)
}

/// Like [`local`], with the whole `scope` written out.
pub(crate) fn scoped(scope: &str, check: &str) -> Result<Checks, String> {
    let indented: String = check.lines().map(|l| format!("    {l}\n")).collect();
    let text = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Decision\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {scope}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n{indented}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let layer = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), text)]),
        &lighthouse_test_support::cel(),
    )
    .map_err(|e| e.to_string())?;
    Checks::new(&lighthouse_test_support::composition(), "local", &layer).map_err(|e| e.to_string())
}

pub(crate) fn found(plugin: &Checks, w: &World) -> Vec<(String, u32)> {
    w.check_in(
        &Subject {
            plugin,
            id: "local",
        },
        "local/probe",
        json!({}),
    )
}

#[test]
fn symbols_are_selected_with_their_facts() {
    let plugin = local(
        "symbol",
        "select: symbol\nwhere: 'object.kind == \"var\" && object.visibility == \"public\"'\nmessage: 'public var {{ object.name }} in {{ object.module }}'\nevidence:\n  name: object.name",
    )
    .unwrap();
    let mut w = World::default();
    w.symbol("m", "Shared", SymbolKind::Var, "m/a.ucm");
    let hidden = w.symbol("m", "hidden", SymbolKind::Var, "m/a.ucm");
    w.private(&hidden);
    w.func("m", "Run", "m/a.ucm");
    assert_eq!(w.names(&found(&plugin, &w)), ["Shared"]);
}

#[test]
fn functions_carry_their_summary_and_callers() {
    let plugin = local(
        "symbol",
        "select: function\nwhere: 'object.statements > 5 && size(object.callers) == 0'\nmessage: 'dead and long: {{ object.name }}'",
    )
    .unwrap();
    let mut w = World::default();
    let long = w.func("m", "long", "m/a.ucm");
    w.summarize(&long, 9, &[]);
    let used = w.func("m", "used", "m/a.ucm");
    w.summarize(&used, 9, &[]);
    let caller = w.func("m", "caller", "m/a.ucm");
    w.edge(EdgeKind::Calls, &caller, &used);
    assert_eq!(w.names(&found(&plugin, &w)), ["long"]);
}

#[test]
fn edges_are_judged_once_over_the_project() {
    let plugin = local(
        "project",
        "select: edge\nwhere: 'object.kind == \"calls\" && object.from.module.startsWith(\"domain\") && object.to.module.startsWith(\"infra\")'\nmessage: '{{ object.from.name }} reaches {{ object.to.module }}'",
    )
    .unwrap();
    let mut w = World::default();
    let domain = w.func("domain", "Run", "domain/a.ucm");
    let infra = w.func("infra", "Save", "infra/a.ucm");
    let other = w.func("app", "Main", "app/a.ucm");
    w.edge(EdgeKind::Calls, &domain, &infra);
    w.edge(EdgeKind::Calls, &other, &infra);
    w.edge(EdgeKind::References, &domain, &infra);
    assert_eq!(w.names(&found(&plugin, &w)), ["Run"]);
}

#[test]
fn modules_and_files_are_selected_too() {
    let modules = local(
        "project",
        "select: module\nwhere: 'size(object.symbols) > 1'\nmessage: '{{ object.path }} has {{ size(object.symbols) }}'",
    )
    .unwrap();
    let mut w = World::default();
    w.module("big", None, None);
    w.module("small", None, None);
    w.func("big", "A", "big/a.ucm");
    w.func("big", "B", "big/a.ucm");
    w.func("small", "C", "small/a.ucm");
    assert_eq!(found(&modules, &w), [("big/a.ucm".to_owned(), 1)]);

    let files = local(
        "symbol",
        "select: file\nwhere: 'size(object.symbols) > 1 && !object.test'\nmessage: '{{ object.path }}'",
    )
    .unwrap();
    assert_eq!(found(&files, &w), [("big/a.ucm".to_owned(), 1)]);
}

#[test]
fn tests_are_selected_with_their_targets() {
    let plugin = local(
        "test",
        "select: test\nwhere: 'object.target_count == 0'\nmessage: '{{ object.name }} tests nothing'",
    )
    .unwrap();
    let mut w = World::default();
    let target = w.func("m", "Get", "m/a.ucm");
    let empty = w.symbol("m", "TestNothing", SymbolKind::Test, "m/a_test.ucm");
    let full = w.symbol("m", "TestGet", SymbolKind::Test, "m/a_test.ucm");
    w.test_case(&empty, &[]);
    w.test_case(&full, &[&target]);
    assert_eq!(w.names(&found(&plugin, &w)), ["TestNothing"]);
}

#[test]
fn error() {
    let cases = [
        (
            "symbol",
            "select: symbol\nwhere: 'object.name =='\nmessage: x",
            "where",
        ),
        (
            "symbol",
            "select: symbol\nwhere: 'true'\nmessage: '{{ object.name'",
            "never closed",
        ),
        (
            "symbol",
            "select: symbol\nwhere: 'true'\nmessage: '{{ ( }}'",
            "message",
        ),
        (
            "symbol",
            "select: nonsense\nwhere: 'true'\nmessage: x",
            "nonsense",
        ),
        (
            "symbol",
            "select: edge\nwhere: 'true'\nmessage: x",
            "cannot run over",
        ),
        (
            "symbol",
            "select: symbol\nwhere: 'true'\nmessage: x\nextra: 1",
            "extra",
        ),
        (
            "symbol",
            "select: symbol\nvariables:\n  - { name: a, expression: '1' }\n  - { name: a, expression: '2' }\nwhere: 'true'\nmessage: x",
            "`a` is defined twice",
        ),
        (
            "symbol",
            "select: symbol\nvariables:\n  - { name: object, expression: '1' }\nwhere: 'true'\nmessage: x",
            "`object` is not a usable name",
        ),
        (
            "symbol",
            "select: symbol\nvariables:\n  - { name: weight, params: [k], expression: 'k + object.span.start.line' }\nwhere: 'weight(1) > 0'\nmessage: x",
            "`object` is not a parameter",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' ? true : nope(1)\"\nmessage: x",
            "`nope` is not a function",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' ? true : object.name.startsWithh('a')\"\nmessage: x",
            "`startsWithh` is not a function",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' || regex.matchs(object.name, 'a')\"\nmessage: x",
            "`regex.matchs` is not a function",
        ),
        (
            "symbol",
            "select: symbol\nvariables:\n  - { name: plus, params: [n], expression: 'n + 1' }\nwhere: 'object.name == \"x\" ? true : plus(1, 2) > 0'\nmessage: x",
            "`plus` takes 1 argument(s), not 2",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' || glob.matches(object.name)\"\nmessage: x",
            "`glob.matches` takes 2 argument(s), not 1",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' || regex.replace(object.name, 'a') == ''\"\nmessage: x",
            "`regex.replace` takes 3 or 4 argument(s), not 2",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' || [1].misplaced(2).size() > 0\"\nmessage: x",
            "`misplaced` (called on a value) takes 0 argument(s), not 1",
        ),
        (
            "symbol",
            "select: symbol\nwhere: \"object.name == 'x' || misplaced([1]).size() > 0\"\nmessage: x",
            "`misplaced` is not a function",
        ),
    ];
    for (scope, rule, reason) in cases {
        let error = local(scope, rule).err().unwrap_or_default();
        assert!(error.contains(reason), "`{reason}` not in `{error}`");
    }
}

#[test]
fn an_expression_with_an_execution_error_leaves_the_analysis_incomplete() {
    let plugin = local(
        "symbol",
        "select: symbol\nwhere: 'object.nothing == 1'\nmessage: x",
    )
    .unwrap();
    let mut w = World::default();
    w.func("m", "Run", "m/a.ucm");
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| found(&plugin, &w)));
    assert!(outcome.is_err(), "an execution error is not a silent pass");
}

#[test]
fn a_variable_nothing_reads_is_not_evaluated() {
    let plugin = local(
        "symbol",
        "select: symbol\nvariables:\n  - { name: per_symbol, expression: 'object.nothing' }\n  - { name: per_file, expression: '1 / 0' }\nwhere: 'true'\nmessage: x",
    )
    .unwrap();
    let mut w = World::default();
    w.func("m", "Run", "m/a.ucm");
    assert_eq!(w.names(&found(&plugin, &w)), ["Run"]);
}

#[test]
fn a_variable_only_the_message_reads_is_found_for_a_finding_alone() {
    let plugin = local(
        "symbol",
        "select: symbol\nvariables:\n  - { name: shown, expression: 'object.name + string(1 / (size(object.name) - 5))' }\nwhere: 'object.name == \"Run\"'\nmessage: '{{ variables.shown }}'",
    )
    .unwrap();
    let mut w = World::default();
    w.func("m", "Run", "m/a.ucm");
    w.func("m", "Other", "m/a.ucm");
    assert_eq!(w.names(&found(&plugin, &w)), ["Run"]);
}

#[test]
fn a_variable_that_reads_the_subject_is_found_when_a_later_one_reads_it() {
    let plugin = local(
        "symbol",
        "select: symbol\nvariables:\n  - { name: size_of, expression: 'size(object.name)' }\n  - { name: long, expression: 'variables.size_of > 3' }\nwhere: 'variables.long'\nmessage: x",
    )
    .unwrap();
    let mut w = World::default();
    w.func("m", "Run", "m/a.ucm");
    w.func("m", "Longer", "m/a.ucm");
    assert_eq!(w.names(&found(&plugin, &w)), ["Longer"]);
}

#[test]
fn a_file_variable_that_fails_when_read_is_the_error_naming_it() {
    let plugin = local(
        "symbol",
        "select: symbol\nvariables:\n  - { name: broken, expression: '1 / 0' }\nwhere: 'variables.broken > 0'\nmessage: x",
    )
    .unwrap();
    let mut w = World::default();
    w.func("m", "Run", "m/a.ucm");
    let failed =
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| found(&plugin, &w))).unwrap_err();
    let message = failed
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| failed.downcast_ref::<&str>().map(|s| (*s).to_owned()))
        .unwrap_or_default();
    assert!(message.contains("variable `broken`"), "{message}");
}

#[test]
fn local_files_need_the_local_prefix_and_a_cel_check_and_inline_examples() {
    let files = |text: &str| BTreeMap::from([("x.yaml".to_owned(), text.to_owned())]);
    let header = |name: &str| {
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Decision\nmetadata:\n  name: {name}\nspec:\n  title: t\n  context: i\n  scope: {{ subject: symbol }}\n  requirement: A MUST b.\n"
        )
    };
    assert!(
        Catalog::from_local(files(&header("other/x")), &lighthouse_test_support::cel())
            .unwrap_err()
            .to_string()
            .contains("local/<name>")
    );
    let sourced = format!(
        "{}  examples:\n    - name: e\n      language: text\n      kind: valid\n      files: [{{ path: a, source: a.txt }}]\n",
        header("local/x")
    );
    assert!(
        Catalog::from_local(files(&sourced), &lighthouse_test_support::cel())
            .unwrap_err()
            .to_string()
            .contains("does not exist")
    );
    assert!(
        Catalog::from_local(files(&header("local/x")), &lighthouse_test_support::cel()).is_ok()
    );
}

#[test]
fn declarative_is_empty() {
    let probe = local("symbol", "select: symbol\nwhere: 'true'\nmessage: x").unwrap();
    assert!(!probe.is_empty());
    let elsewhere = Checks::new(
        &lighthouse_test_support::composition(),
        "elsewhere",
        lighthouse_test_support::bundled(),
    )
    .unwrap();
    assert!(elsewhere.is_empty());
}

#[test]
fn declarative_bundled_rules() {
    let rules = |pack: &str| {
        Checks::new(
            &lighthouse_test_support::composition(),
            pack,
            lighthouse_test_support::bundled(),
        )
        .unwrap()
        .rules()
    };
    assert!(!rules("design").is_empty());
    assert!(rules("elsewhere").is_empty());
}

#[test]
fn a_module_of_test_code_is_a_subject_only_as_the_scope_says() {
    let check = "select: module\nwhere: 'true'\nmessage: '{{ object.path }}'";
    let mut w = World::default();
    w.module("prod", None, None);
    w.module("prod_tests", None, Some("prod"));
    w.func("prod", "A", "prod/a.ucm");
    w.func("prod_tests", "B", "prod_tests/a.ucm");
    let at = |scope: &str| -> Vec<String> {
        let plugin = scoped(scope, check).unwrap();
        found(&plugin, &w)
            .into_iter()
            .map(|(file, _)| file)
            .collect()
    };

    assert_eq!(at("{ subject: module }"), ["prod/a.ucm"]);
    assert_eq!(at("{ subject: module, tests: only }"), ["prod_tests/a.ucm"]);
    assert_eq!(at("{ subject: module, tests: include }").len(), 2);
}

#[test]
fn a_related_node_is_the_same_kind_of_value() {
    let plugin = local(
        "symbol",
        "select: function\nwhere: 'object.callers.exists(c, c.doc == \"\" && c.span.start.line > 0 && c.kind == \"function\")'\nmessage: '{{ object.name }} has an undocumented caller'",
    )
    .unwrap();
    let mut w = World::default();
    let used = w.func("m", "used", "m/a.ucm");
    let caller = w.func("m", "caller", "m/a.ucm");
    w.func("m", "alone", "m/a.ucm");
    w.edge(EdgeKind::Calls, &caller, &used);

    assert_eq!(w.names(&found(&plugin, &w)), ["used"]);
}

#[test]
#[should_panic(expected = "callers")]
fn a_relation_of_a_related_node_is_an_error_not_a_missing_value() {
    let plugin = local(
        "symbol",
        "select: function\nwhere: 'object.callers.exists(c, size(c.callers) == 0)'\nmessage: '{{ object.name }}'",
    )
    .unwrap();
    let mut w = World::default();
    let used = w.func("m", "used", "m/a.ucm");
    let caller = w.func("m", "caller", "m/a.ucm");
    w.edge(EdgeKind::Calls, &caller, &used);

    found(&plugin, &w);
}

#[test]
fn a_method_without_an_owner_is_not_hidden_by_it() {
    // What `design/signature-size` asks: a method is reachable unless its owner is
    // private. With no owner there is nothing to hide it, as it was when the
    // owner of a node without one had an empty visibility.
    let plugin = local(
        "symbol",
        "select: function\nwhere: 'object.kind == \"method\" && (object.owner == null || object.owner.visibility != \"private\")'\nmessage: '{{ object.name }} is reachable'",
    )
    .unwrap();
    let mut w = World::default();
    let orphan = w.symbol("m", "orphan", SymbolKind::Method, "m/a.ucm");
    w.summarize(&orphan, 1, &[]);
    let hidden_owner = w.symbol("m", "Hidden", SymbolKind::Type, "m/a.ucm");
    w.private(&hidden_owner);
    let hidden = w.member(&hidden_owner, "hidden", SymbolKind::Method, "m/a.ucm");
    w.summarize(&hidden, 1, &[]);
    let open_owner = w.symbol("m", "Open", SymbolKind::Type, "m/a.ucm");
    let open = w.member(&open_owner, "open", SymbolKind::Method, "m/a.ucm");
    w.summarize(&open, 1, &[]);

    assert_eq!(w.names(&found(&plugin, &w)), ["orphan", "open"]);
}

/// The decision `local/probe` of `local`, as the catalog holds it.
fn probe(scope: &str, check: &str) -> lighthouse_spec::Decision {
    probe_with_fix(scope, check, None)
}

fn probe_with_fix(scope: &str, check: &str, edits: Option<&str>) -> lighthouse_spec::Decision {
    let indented: String = check.lines().map(|l| format!("    {l}\n")).collect();
    let fix = edits.map_or_else(String::new, |edits| {
        format!("  fix:\n    safety: unsafe\n    type: cel\n    edits: {edits:?}\n")
    });
    let text = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Decision\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: {scope}, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n{indented}{fix}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let layer = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), text)]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    layer.decision("local/probe").unwrap().clone()
}

#[test]
fn a_member_call_with_a_known_wrong_receiver_is_rejected_at_load() {
    let bad = probe(
        "symbol",
        "select: symbol\nwhere: \"'abc'.misplaced().size() > 0\"\nmessage: x",
    );
    let error =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &bad, |_| None)
            .unwrap_err()
            .to_string();
    assert!(
        error.contains("expects a `list` receiver, got `string`"),
        "{error}"
    );
}

#[test]
fn file_annotations_can_only_be_read_by_annotation_checks() {
    let bad = probe(
        "file",
        "select: file\nwhere: object.annotations.size() > 0\nmessage: x",
    );
    let error =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &bad, |_| None)
            .unwrap_err()
            .to_string();
    assert!(
        error.contains("`request.file.annotations` is only available with `select: annotation`"),
        "{error}"
    );
}

#[test]
fn file_annotations_cannot_be_reached_through_a_variable_or_function() {
    for check in [
        "select: file\nvariables:\n  - name: source\n    expression: request.file\nwhere: variables.source.annotations.size() > 0\nmessage: x",
        "select: file\nvariables:\n  - name: has_annotations\n    params: [source]\n    expression: source.annotations.size() > 0\nwhere: has_annotations(request.file)\nmessage: x",
    ] {
        let bad = probe("file", check);
        let error = lighthouse_checks::probe::revision(
            &lighthouse_test_support::composition(),
            &bad,
            |_| None,
        )
        .unwrap_err()
        .to_string();
        assert!(
            error
                .contains("`request.file.annotations` is only available with `select: annotation`"),
            "{error}"
        );
    }
}

#[test]
fn the_check_revision_names_the_libraries_its_expressions_call() {
    let globs = probe(
        "symbol",
        "select: symbol\nwhere: \"glob.matches(object.module, 'a/**')\"\nmessage: x",
    );
    let (used, revision) =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &globs, |_| {
            None
        })
        .unwrap();
    assert_eq!(
        used.keys().collect::<Vec<_>>(),
        ["lang-cel/glob"],
        "only the library it calls"
    );

    let (_, bumped) =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &globs, |id| {
            (id == "lang-cel/glob").then(|| "9.9.9".to_owned())
        })
        .unwrap();
    assert_ne!(
        revision, bumped,
        "a used library's version is in the revision"
    );

    let (_, other) =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &globs, |id| {
            (id == "lang-cel/regex").then(|| "9.9.9".to_owned())
        })
        .unwrap();
    assert_eq!(revision, other, "an unused library's version is not");
}

#[test]
fn the_check_revision_includes_libraries_used_by_fixes_and_cel_bind() {
    let decision = probe(
        "symbol",
        "select: symbol\nwhere: \"cel.bind(x, 1, x > 0)\"\nmessage: x",
    )
    .map_spec(|mut spec| {
        spec.fix = Some(lighthouse_spec::Fix {
            safety: lighthouse_model::Safety::Unsafe,
            requires: Vec::new(),
            priority: 0,
            kind: lighthouse_spec::FixKind::Cel {
                edits: "glob.matches(object.name, 'foo') ? [] : []".to_owned(),
                scope: None,
            },
        });
        spec
    });
    let (used, revision) = lighthouse_checks::probe::revision(
        &lighthouse_test_support::composition(),
        &decision,
        |_| None,
    )
    .unwrap();
    assert_eq!(
        used.keys().map(String::as_str).collect::<Vec<_>>(),
        ["lang-cel/bind", "lang-cel/glob"]
    );
    let (_, changed) = lighthouse_checks::probe::revision(
        &lighthouse_test_support::composition(),
        &decision,
        |id| (id == "lang-cel/glob").then(|| "9.9.9".to_owned()),
    )
    .unwrap();
    assert_ne!(
        revision, changed,
        "a fix's library version is part of checkRevision"
    );
}

#[test]
fn a_decision_that_calls_no_library_has_a_revision_no_library_changes() {
    let plain = probe(
        "symbol",
        "select: symbol\nwhere: \"object.name.startsWith('a')\"\nmessage: x",
    );
    let (used, revision) =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &plain, |_| {
            None
        })
        .unwrap();
    assert!(used.is_empty());
    let (_, bumped) =
        lighthouse_checks::probe::revision(&lighthouse_test_support::composition(), &plain, |_| {
            Some("9.9.9".to_owned())
        })
        .unwrap();
    assert_eq!(revision, bumped);
}

#[test]
fn the_function_catalog_is_what_the_plugin_registers_and_the_runtime_has() {
    let composition = lighthouse_test_support::composition();
    let catalog = composition.functions();
    let registry = lighthouse_test_support::registry();
    let registered: Vec<String> = registry
        .cel()
        .functions()
        .iter()
        .map(|c| {
            format!(
                "{} {} {:?}",
                c.library, c.function.name, c.function.receiver
            )
        })
        .collect();
    let composed: Vec<String> = catalog
        .iter()
        .map(|c| {
            format!(
                "{} {} {:?}",
                c.library, c.function.name, c.function.receiver
            )
        })
        .collect();
    assert_eq!(registered, composed);
    for entry in catalog {
        let call = match &entry.function.receiver {
            Some(_) => format!("[1].{}", entry.function.name),
            None => entry.function.name.clone(),
        };
        let args = entry.function.overloads[0].params.len();
        if entry.function.name == "cel.bind" {
            continue;
        }
        let args = vec!["null"; args].join(", ");
        let source = format!("{call}({args})");
        let cel = composition.cel();
        let outcome = cel.compile(&source).unwrap().execute(&cel.context());
        assert!(
            !matches!(outcome, Err(cel::ExecutionError::UndeclaredReference(_))),
            "{source}: {outcome:?}"
        );
    }
}

struct Failing {
    manifest: lighthouse_plugin::PluginManifest,
}

struct FailingLibrary(lighthouse_plugin::CelLibraryManifest);

impl lighthouse_plugin::CelLibrary for FailingLibrary {
    fn manifest(&self) -> &lighthouse_plugin::CelLibraryManifest {
        &self.0
    }

    fn register(&self, _: &mut cel::Env) -> Result<(), lighthouse_plugin::Error> {
        Err(lighthouse_plugin::Error::Failed("no room".to_owned()))
    }
}

impl lighthouse_plugin::Plugin for Failing {
    fn manifest(&self) -> &lighthouse_plugin::PluginManifest {
        &self.manifest
    }

    fn cel_libraries(&self) -> Vec<Box<dyn lighthouse_plugin::CelLibrary>> {
        vec![Box::new(FailingLibrary(
            lighthouse_plugin::CelLibraryManifest {
                id: "bad/lib".to_owned(),
                version: "1.0.0".to_owned(),
                functions: Vec::new(),
            },
        ))]
    }
}

#[test]
fn compose_from_names_the_library_that_cannot_register() {
    let mut registry = lighthouse_plugin::Registry::default();
    registry
        .register(&Failing {
            manifest: lighthouse_plugin::PluginManifest {
                id: "bad".to_owned(),
                version: "1".to_owned(),
            },
        })
        .unwrap();

    let error = lighthouse_checks::compose_from(&registry).err().unwrap();

    assert!(
        error.contains("`bad/lib`") && error.contains("no room"),
        "{error}"
    );
}

#[test]
fn bundled() {
    let comp = lighthouse_checks::compose(&lighthouse_test_support::libraries()).unwrap();

    let first = comp.bundled().unwrap();
    let second = comp.bundled().unwrap();

    assert!(first.decision("core/max-lines").is_some());
    assert!(std::ptr::eq(first, second), "validated once");
}
