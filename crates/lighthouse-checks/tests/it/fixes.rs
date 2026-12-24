//! Fixes compiled from rules: the edits a CEL expression returns for a
//! finding, lowered to the edit IR. A command fix is run by the fix run itself, which the engine tests.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use lighthouse_checks::Checks;
use lighthouse_model::{
    Diagnostic, Fingerprint, Params, Position, Severity, Span,
    ucm::{
        Anchor, EditOp, File, FixOutcome, Fragment, Node, Owner, Place, Project, Symbol, SymbolId,
        SymbolKind, Visibility,
    },
};
use lighthouse_plugin::{Error, FixRequest, FixRule, Fixer, Plugin, ValuesRequest, Workspace};
use lighthouse_spec::Catalog;
use serde_json::{Value, json};

const FILE: &str = "a.src";

fn span(from: (u32, u32), to: (u32, u32)) -> Span {
    Span {
        start: Position {
            line: from.0,
            col: from.1,
        },
        end: Position {
            line: to.0,
            col: to.1,
        },
    }
}

fn id(name: &str) -> SymbolId {
    SymbolId::new("m", &[], name, SymbolKind::Function)
}

/// Functions `names`, one line each, in that order.
fn project(names: &[&str]) -> Project {
    declared(names, true)
}

/// The same, with the extents of the declarations when `extents`.
fn declared(names: &[&str], extents: bool) -> Project {
    let (symbols, places): (Vec<Symbol>, Vec<Place>) = names
        .iter()
        .enumerate()
        .map(|(n, name)| {
            let at = span(
                (u32::try_from(n).unwrap() + 1, 1),
                (u32::try_from(n).unwrap() + 1, 10),
            );
            let place = Place {
                extent: extents.then_some(at),
                ..Place::new(id(name), at)
            };
            let symbol = Symbol {
                id: id(name),
                kind: SymbolKind::Function,
                visibility: Visibility::Private,
                owner: None,
                file: FILE.into(),
                name: (*name).to_owned(),
                optional: false,
                type_ref: None,
                embedded: false,
                implementation: false,
                implements: Vec::new(),
            };
            (symbol, place)
        })
        .unzip();
    Project::merge([Fragment {
        files: vec![File {
            path: FILE.into(),
            language: "src".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
            ..Default::default()
        }],
        modules: vec![lighthouse_model::ucm::Module {
            path: "m".to_owned(),
            name: None,
            test_of: None,
            language: None,
            example: false,
        }],
        places,
        symbols,
        functions: names
            .iter()
            .map(|name| {
                serde_json::from_value(json!({
                    "symbol": id(name), "max_nesting": 0, "statements": 1, "top_level": 1,
                    "params": 0, "returns": 0, "tokens": 1, "flow": [], "forwards_to": null,
                }))
                .unwrap()
            })
            .collect(),
        ..Fragment::default()
    }])
}

const EXAMPLES: &str = "  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
      fixed: [{ path: a.txt, body: y }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";

/// A rule `id` with `fix` and `check`, as a document.
fn document(id: &str, fix: &str, check: &str) -> String {
    let indented: String = fix.lines().map(|l| format!("    {l}\n")).collect();
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: {id}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: file }}\n  requirement: A probe MUST hold.\n  severity: error\n{check}  fix:\n{indented}{EXAMPLES}"
    )
}

const CEL: &str = "  check:\n    type: cel\n    select: file\n    where: 'true'\n    message: m\n";

/// A rule `local/probe` whose fix is `fix`.
fn local_layer(fix: &str) -> Result<Catalog, lighthouse_spec::Error> {
    let text = document("local/probe", fix, CEL);
    Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), text)]),
        &lighthouse_test_support::cel(),
    )
}

fn fixer(fix: &str, pack: &str) -> Box<dyn Fixer> {
    let layer = local_layer(fix).unwrap();
    let plugin = Checks::new(&lighthouse_test_support::composition(), pack, &layer).unwrap();
    plugin.fixers().remove(0)
}

fn local(fix: &str) -> Box<dyn Fixer> {
    fixer(fix, "local")
}

fn finding(symbol: Option<&str>, evidence: Value) -> Diagnostic {
    let mut d = Diagnostic::new(
        "local/probe",
        Severity::Error,
        "m",
        FILE,
        span((2, 3), (2, 8)),
        Fingerprint::new("local/probe", FILE, ""),
    );
    d.symbol = symbol.map(|n| id(n).as_str().to_owned());
    d.evidence = evidence;
    d
}

fn run(
    fixer: &dyn Fixer,
    project: &Project,
    finding: &Diagnostic,
    text: &str,
) -> Result<FixOutcome, Error> {
    let rule = FixRule {
        id: "local/probe".to_owned(),
        requirement: String::new(),
        context: String::new(),
    };
    let root = tempfile::tempdir().unwrap();
    let ws = Workspace::new(root.path());
    let params = Params::new();
    let natives = json!({});
    let queries = lighthouse_checks::probe::queries(project);
    let values = fixer.values(&ValuesRequest {
        file: Path::new(FILE),
        params: &params,
        project,
        queries: &queries,
        workspace: &ws,
        text,
    })?;
    fixer.fix(&FixRequest {
        file: &finding.file,
        finding: Some(finding),
        attributes: &natives,
        rule: &rule,
        params: &params,
        project,
        queries: &queries,
        workspace: &ws,
        text,
        values: &Arc::new(values),
    })
}

fn ops(outcome: FixOutcome) -> Vec<EditOp> {
    match outcome {
        FixOutcome::Proposed { ops, .. } => ops,
        FixOutcome::Declined { reason } => panic!("declined: {reason}"),
    }
}

fn reason(outcome: FixOutcome) -> String {
    match outcome {
        FixOutcome::Declined { reason } => reason,
        FixOutcome::Proposed { .. } => panic!("proposed"),
    }
}

fn node(name: &str) -> Node {
    Node::Symbol(id(name))
}

fn evaluate(fix: &str, finding: &Diagnostic) -> Result<FixOutcome, Error> {
    run(local(fix).as_ref(), &project(&["a", "b", "c"]), finding, "")
}

#[test]
fn a_move_takes_its_node_and_anchor_from_the_finding() {
    let fix = "safety: unsafe\ntype: cel\nedits: '[move(request.finding.evidence.callee, after(request.finding.evidence.caller))]'";
    let evidence = json!({ "callee": id("a").as_str(), "caller": id("c").as_str() });

    let outcome = evaluate(fix, &finding(Some("a"), evidence)).unwrap();

    let FixOutcome::Proposed {
        ops,
        safety,
        description,
    } = outcome
    else {
        panic!("declined");
    };
    assert_eq!(
        ops,
        [EditOp::Move {
            node: node("a"),
            anchor: Anchor::After(node("c"))
        }]
    );
    assert_eq!(safety, lighthouse_model::Safety::Unsafe);
    assert_eq!(description, "Probe");
}

#[test]
fn a_move_before_is_a_before_anchor() {
    let fix = "safety: safe\ntype: cel\nedits: '[move(request.finding.symbol, before(request.finding.evidence.first))]'";
    let evidence = json!({ "first": id("b").as_str() });

    let got = ops(evaluate(fix, &finding(Some("a"), evidence)).unwrap());

    assert_eq!(
        got,
        [EditOp::Move {
            node: node("a"),
            anchor: Anchor::Before(node("b"))
        }]
    );
}

#[test]
fn the_expression_chooses_which_edits_apply() {
    let fix = "safety: safe\ntype: cel\nedits: >-\n  request.finding.evidence.role == 'fixture' ? [move(request.finding.symbol, before(request.finding.evidence.at))]\n  : request.finding.evidence.role == 'helper' ? [move(request.finding.symbol, after(request.finding.evidence.at))]\n  : []";
    let at = id("c").as_str().to_owned();

    let fixture = ops(evaluate(
        fix,
        &finding(Some("a"), json!({ "role": "fixture", "at": at })),
    )
    .unwrap());
    let helper = ops(evaluate(
        fix,
        &finding(Some("a"), json!({ "role": "helper", "at": at })),
    )
    .unwrap());
    let neither =
        reason(evaluate(fix, &finding(Some("a"), json!({ "role": "x", "at": at }))).unwrap());

    assert!(matches!(
        &fixture[..],
        [EditOp::Move {
            anchor: Anchor::Before(_),
            ..
        }]
    ));
    assert!(matches!(
        &helper[..],
        [EditOp::Move {
            anchor: Anchor::After(_),
            ..
        }]
    ));
    assert_eq!(neither, "the fix proposes no edit");
}

#[test]
fn remove_names_a_node_or_a_span() {
    let node_fix = "safety: unsafe\ntype: cel\nedits: '[remove(request.finding.symbol)]'";
    let range_fix = "safety: unsafe\ntype: cel\nedits: '[remove(request.finding.span)]'";
    let bare_fix = "safety: unsafe\ntype: cel\nedits: '[remove({\"start\": request.finding.span.start, \"end\": request.finding.span.end})]'";

    let by_node = ops(evaluate(node_fix, &finding(Some("b"), json!({}))).unwrap());
    let by_range = ops(evaluate(range_fix, &finding(None, json!({}))).unwrap());
    let by_bare = ops(evaluate(bare_fix, &finding(None, json!({}))).unwrap());

    assert_eq!(by_node, [EditOp::Delete { node: node("b") }]);
    let range = [EditOp::DeleteRange {
        file: PathBuf::from(FILE),
        span: span((2, 3), (2, 8)),
    }];
    assert_eq!(by_range, range);
    assert_eq!(by_bare, range, "a span without a file is in the finding's");
}

#[test]
fn rename_and_replace_take_their_text_from_cel() {
    let rename = "safety: unsafe\ntype: cel\nedits: \"[rename(request.finding.symbol, 'aNew' + string(1 + 1))]\"";
    let replace = "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, '// ' + request.rule.id)]\"";

    let renamed = ops(evaluate(rename, &finding(Some("a"), json!({}))).unwrap());
    let replaced = ops(evaluate(replace, &finding(Some("a"), json!({}))).unwrap());

    assert_eq!(
        renamed,
        [EditOp::Rename {
            symbol: id("a"),
            name: "aNew2".to_owned()
        }]
    );
    assert_eq!(
        replaced,
        [EditOp::Replace {
            file: PathBuf::from(FILE),
            span: span((2, 3), (2, 8)),
            text: "// local/probe".to_owned()
        }]
    );
}

#[test]
fn add_inserts_text_at_an_anchor() {
    let text = "one\ntwo\n";
    let at = |anchor: &str| {
        let fix = format!("safety: unsafe\ntype: cel\nedits: \"[add({anchor}, 'x')]\"");
        let outcome = run(
            local(&fix).as_ref(),
            &project(&["a", "b", "c"]),
            &finding(Some("b"), json!({})),
            text,
        )
        .unwrap();
        ops(outcome)
    };
    let inserted = |line: u32, col: u32| {
        let at = Position { line, col };
        [EditOp::Replace {
            file: PathBuf::from(FILE),
            span: Span { start: at, end: at },
            text: "x\n".to_owned(),
        }]
    };

    assert_eq!(at("before(request.finding.symbol)"), inserted(2, 1));
    assert_eq!(at("after(request.finding.symbol)"), inserted(3, 1));
    assert_eq!(at("start(request.file.path)"), inserted(1, 1));
    assert_eq!(at("end(request.file.path)"), inserted(3, 1));
}

#[test]
fn add_ends_its_text_with_the_line_ending_of_the_file() {
    let fix = "safety: unsafe\ntype: cel\nedits: \"[add(start(request.file.path), 'x'), add(end(request.file.path), 'y\\\\n')]\"";

    let crlf = ops(run(
        local(fix).as_ref(),
        &project(&["a"]),
        &finding(Some("a"), json!({})),
        "one\r\ntwo\r\n",
    )
    .unwrap());

    let texts: Vec<&str> = crlf
        .iter()
        .map(|op| match op {
            EditOp::Replace { text, .. } => text.as_str(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(texts, ["x\r\n", "y\n"], "terminated only when it was not");
}

#[test]
fn replacing_a_symbol_whose_provider_reports_no_extent_declines() {
    let fix = "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.symbol, 'x')]\"";
    let bare = declared(&["a"], false);

    let outcome = run(
        local(fix).as_ref(),
        &bare,
        &finding(Some("a"), json!({})),
        "",
    )
    .unwrap();

    assert!(reason(outcome).contains("has no extent"));
}

#[test]
fn an_expression_that_fails_is_an_error_naming_the_fix() {
    let fix = "safety: unsafe\ntype: cel\nedits: '[remove(request.finding.evidence.missing)]'";

    let error = evaluate(fix, &finding(None, json!({}))).unwrap_err();

    assert!(error.to_string().contains("local/probe: fix:"), "{error}");
}

#[test]
fn a_function_the_fix_never_calls_in_a_branch_no_example_takes_is_found_at_load() {
    let fix =
        "safety: unsafe\ntype: cel\nedits: \"request.file.path == 'x' ? [] : [remove(nope(1))]\"";
    let layer = local_layer(fix).unwrap();

    let error = Checks::new(&lighthouse_test_support::composition(), "local", &layer)
        .err()
        .unwrap()
        .to_string();

    assert!(error.contains("`nope` is not a function"), "{error}");
}

#[test]
fn edits_that_are_not_a_list_are_an_error() {
    let fix = "safety: unsafe\ntype: cel\nedits: remove(request.finding.span)";

    let error = evaluate(fix, &finding(None, json!({}))).unwrap_err();

    assert!(error.to_string().contains("not a list"), "{error}");
}

#[test]
fn a_node_that_is_not_a_symbol_id_declines() {
    let fix = "safety: unsafe\ntype: cel\nedits: \"[remove('nope')]\"";

    let why = reason(evaluate(fix, &finding(None, json!({}))).unwrap());

    assert!(why.contains("not a symbol id"), "{why}");
}

const BY_RANK: &str = "safety: safe\ntype: cel\nedits: \"[reorder(request.file.symbols.filter(s, s.name in ranks).sortBy(s, ranks[s.name]))]\"";

fn reorder(table: &str, names: &[&str]) -> FixOutcome {
    let fix = BY_RANK.replace("ranks", table);
    run(
        local(&fix).as_ref(),
        &project(names),
        &finding(Some(names[0]), json!({})),
        "",
    )
    .unwrap()
}

#[test]
fn reorder_lists_the_ordered_declarations_by_rank_and_keeps_ties_in_source_order() {
    let got = ops(reorder(
        "{'a': 2, 'b': 0, 'c': 1, 'd': 0}",
        &["a", "b", "c", "d"],
    ));

    assert_eq!(
        got,
        [EditOp::Reorder {
            owner: Owner::File(FILE.into()),
            order: vec![node("b"), node("d"), node("c"), node("a")]
        }]
    );
}

#[test]
fn reorder_leaves_out_what_the_expression_leaves_out() {
    let got = ops(reorder("{'a': 1, 'c': 0}", &["a", "b", "c"]));

    assert_eq!(
        got,
        [EditOp::Reorder {
            owner: Owner::File(FILE.into()),
            order: vec![node("c"), node("a")]
        }]
    );
}

#[test]
fn reorder_proposes_no_edit_when_nothing_would_move() {
    let why = reason(reorder("{'a': 0, 'b': 1}", &["a", "b"]));

    assert_eq!(why, "the fix proposes no edit");
}

#[test]
fn the_fixer_carries_the_capabilities_the_fix_requires() {
    let fix = "safety: safe\nrequires: [extent, complete-references]\ntype: cel\nedits: '[remove(request.finding.symbol)]'";

    let fixer = local(fix);

    assert_eq!(
        fixer.manifest().requires,
        [
            lighthouse_model::ucm::Capability::Extent,
            lighthouse_model::ucm::Capability::CompleteReferences
        ]
    );
    assert_eq!(fixer.manifest().id, "local/probe");
}

#[test]
fn the_constructors_a_fix_calls_say_what_it_requires() {
    use lighthouse_model::ucm::Capability::{CompleteReferences, Extent};
    let requires = |edits: &str| {
        local(&format!("safety: unsafe\ntype: cel\nedits: \"{edits}\""))
            .manifest()
            .requires
            .clone()
    };

    assert_eq!(
        requires("[rename(request.finding.symbol, 'x')]"),
        [CompleteReferences]
    );
    assert_eq!(
        requires("[move(request.finding.symbol, after(request.finding.symbol))]"),
        [Extent]
    );
    assert_eq!(requires("[reorder([])]"), [Extent]);
    assert!(requires("[remove(request.finding.span)]").is_empty());
}

#[test]
fn only_rules_with_a_fix_have_fixers() {
    let plugin = Checks::new(
        &lighthouse_test_support::composition(),
        "design",
        lighthouse_test_support::bundled(),
    )
    .unwrap();

    let ids: Vec<String> = plugin
        .fixers()
        .iter()
        .map(|f| f.manifest().id.clone())
        .collect();

    assert!(ids.contains(&"design/declaration-groups".to_owned()));
    assert!(!ids.contains(&"design/exported-doc".to_owned()));
}

#[test]
fn the_bundled_fixers_of_a_pack_are_those_of_its_rules_with_a_fix() {
    let ids: Vec<String> = Checks::new(
        &lighthouse_test_support::composition(),
        "testing",
        lighthouse_test_support::bundled(),
    )
    .unwrap()
    .fixers()
    .iter()
    .map(|f| f.manifest().id.clone())
    .collect();

    assert_eq!(ids, ["testing/file-layout"]);
}

/// The plugin of a rule about `subject` (a scope and a `select`) whose fix
/// is `fix`, with `check_extra` lines after the check.
fn plugin_about(
    subject: &str,
    select: &str,
    fix: &str,
    check_extra: &str,
) -> Result<Checks, lighthouse_checks::Error> {
    let check = format!(
        "  check:\n    type: cel\n    select: {select}\n    where: 'true'\n    message: m\n{check_extra}"
    );
    let text = document("local/probe", fix, &check).replace(
        "scope: { subject: file }",
        &format!("scope: {{ subject: {subject} }}"),
    );
    let layer = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), text)]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    Checks::new(&lighthouse_test_support::composition(), "local", &layer)
}

/// A fixer of a rule about `subject` (a scope and a `select`), whose fix is `fix`.
fn about(subject: &str, select: &str, fix: &str) -> Box<dyn Fixer> {
    plugin_about(subject, select, fix, "")
        .unwrap()
        .fixers()
        .remove(0)
}

#[test]
fn the_object_of_a_fix_of_a_module_is_the_module_its_check_read() {
    let fix = "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, 'module ' + object.path)]\"";
    let mut about_module = finding(None, json!({}));
    about_module.subject = Some(format!("{FILE}\0m"));

    let outcome = run(
        about("module", "module", fix).as_ref(),
        &project(&["a", "b"]),
        &about_module,
        "",
    )
    .unwrap();

    assert_eq!(
        ops(outcome),
        [EditOp::Replace {
            file: PathBuf::from(FILE),
            span: span((2, 3), (2, 8)),
            text: "module m".to_owned()
        }]
    );
}

#[test]
fn a_finding_that_cannot_be_traced_to_its_object_is_an_error_not_a_null_object() {
    let fix = "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, object.name)]\"";

    let error = run(
        about("symbol", "function", fix).as_ref(),
        &project(&["a"]),
        &finding(None, json!({})),
        "",
    )
    .unwrap_err()
    .to_string();

    assert_eq!(
        error,
        "local/probe: fix: `object` of the finding: the finding names no symbol"
    );
}

#[test]
fn a_fix_reads_a_field_of_the_object_that_only_the_fix_needs() {
    let fix = "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, 'fn ' + object.name)]\"";

    let outcome = run(
        about("symbol", "function", fix).as_ref(),
        &project(&["a", "b"]),
        &finding(Some("b"), json!({})),
        "",
    )
    .unwrap();

    assert_eq!(
        ops(outcome),
        [EditOp::Replace {
            file: PathBuf::from(FILE),
            span: span((2, 3), (2, 8)),
            text: "fn b".to_owned()
        }]
    );
}

#[test]
fn a_fix_reading_the_object_of_a_directive_is_refused_when_the_catalog_loads() {
    let reads =
        "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, object.snippet)]\"";
    let ignores = "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, '')]\"";

    let refused = plugin_about("file", "directive", reads, "");
    let allowed = plugin_about("file", "directive", ignores, "");

    let message = refused.err().expect("refused").to_string();
    assert_eq!(
        message,
        "local/probe: fix: reading `object` of a directive is not supported yet"
    );
    assert!(allowed.is_ok());
}

#[test]
fn a_fix_reading_the_object_of_a_reference_whose_check_sets_an_identity_is_refused() {
    let reads =
        "safety: unsafe\ntype: cel\nedits: \"[replace(request.finding.span, object.from)]\"";
    let identity = "    identity: { subject: 'object.from' }\n";

    let refused = plugin_about("reference", "reference", reads, identity);
    let allowed = plugin_about("reference", "reference", reads, "");

    let message = refused.err().expect("refused").to_string();
    assert_eq!(
        message,
        "local/probe: fix: reading `object` of a reference whose check sets an `identity` is not supported yet"
    );
    assert!(allowed.is_ok());
}

#[test]
fn a_fix_whose_file_variable_reads_one_that_fails_names_the_one_that_failed() {
    let check = "  check:\n    type: cel\n    select: file\n    variables:\n      - name: broken\n        expression: '[0][1]'\n      - name: count\n        expression: 'variables.broken + 1'\n    where: 'true'\n    message: m\n";
    let fix = "safety: unsafe\ntype: cel\nedits: '[replace(request.finding.span, string(variables.count))]'";
    let layer = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), document("local/probe", fix, check))]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let plugin = Checks::new(&lighthouse_test_support::composition(), "local", &layer).unwrap();
    let fixer = plugin.fixers().remove(0);

    let error = run(
        fixer.as_ref(),
        &project(&["a"]),
        &finding(None, json!({})),
        "",
    )
    .expect_err("the variable fails")
    .to_string();

    assert!(
        error.starts_with("local/probe: fix: variable `broken`: "),
        "{error}"
    );
}

#[test]
fn a_fix_that_reads_nothing_of_a_finding_is_the_files() {
    let per_file = |edits: &str| {
        let fix = format!("safety: unsafe\ntype: cel\nedits: \"{edits}\"");
        local(&fix).per_file("rust")
    };

    assert!(per_file("[reorder(request.file.symbols)]"));
    assert!(!per_file("[remove(request.finding.span)]"));
    assert!(!per_file("[remove(object)]"));
    assert!(!per_file(
        "request.module.path == '' ? [] : [reorder(request.file.symbols)]"
    ));
}

#[test]
fn only_errors_which_no_judgment_hides_are_fixed_for_the_whole_file() {
    // Such a fix moves what every finding of the file is about, also one that
    // a judgment would hide, so it is for errors, which none hides.
    let catalog = lighthouse_test_support::bundled();
    let mut whole = Vec::new();
    for pack in ["core", "design", "testing"] {
        let plugin = Checks::new(&lighthouse_test_support::composition(), pack, catalog).unwrap();
        whole.extend(
            plugin
                .fixers()
                .iter()
                .filter(|fixer| {
                    ["go", "rust"]
                        .iter()
                        .any(|language| fixer.per_file(language))
                })
                .map(|fixer| fixer.manifest().id.clone()),
        );
    }

    assert_eq!(whole, ["design/declaration-groups", "testing/file-layout"]);
    for id in whole {
        let rule = catalog.rule(&id).unwrap();
        assert_eq!(rule.severity, Some(Severity::Error), "{id}");
    }
}
