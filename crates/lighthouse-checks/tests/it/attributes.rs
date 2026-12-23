//! Attributes on the graph: evaluated once per file, read like attributes, in a
//! read class of their own, configured by the project, and absent for the
//! languages that have no block.

use std::{collections::BTreeMap, path::Path};

use lighthouse_engine::Run;
use lighthouse_model::ucm::ReferenceKind;

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_spec::Catalog;
use serde_json::json;

/// The local file attribute `local/size` (field `size`, a param `scale` of
/// default 1) whose spec ends with `rest`: its value blocks.
fn size(rest: &str) -> String {
    format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/size\nspec:\n  subject: file\n  field: size\n  description: A size.\n  params:\n    properties:\n      scale:\n        {{ type: integer, default: 1, description: A factor. }}\n{rest}"
    )
}

/// A local layer of `attributes` (whole documents) and a probe `local/<name>`
/// over functions for each of `probes`, each with its `where` and `message`.
fn layer(attributes: &[&str], probes: &[(&str, &str)]) -> (Catalog, Checks) {
    let mut files: BTreeMap<String, String> = attributes
        .iter()
        .enumerate()
        .map(|(at, document)| (format!("attribute-{at}.yaml"), (*document).to_owned()))
        .collect();
    for (name, probe) in probes {
        let rule = format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/{name}\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n{probe}  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
        );
        files.insert(format!("{name}.yaml"), rule);
    }
    let local = Catalog::from_local(files, &lighthouse_test_support::cel()).unwrap();
    let comp = lighthouse_test_support::composition();
    let checks = Checks::new(&comp, "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    (catalog, checks)
}

const VALUE: &str =
    "  value:\n    type: cel\n    expression: 'request.file.symbols.size() * params.scale'\n";
const READS: &str =
    "    where: 'true'\n    message: 'size {{ request.file.size }} of {{ object.name }}'\n";

fn world() -> World {
    let mut w = World::default();
    for name in ["One", "Two", "Three"] {
        w.func("m", name, "m/a.ucm");
    }
    w
}

fn messages(catalog: &Catalog, checks: &Checks, w: &World) -> Result<Vec<String>, String> {
    let subject = Subject {
        plugin: checks,
        id: "local",
    };
    w.try_diagnose_with(catalog, &subject, "local/probe", json!({}))
        .map(|found| {
            let mut found: Vec<String> = found.into_iter().map(|d| d.message).collect();
            found.sort();
            found
        })
}

#[test]
fn an_attribute_is_read_like_a_native() {
    let (catalog, checks) = layer(&[&size(VALUE)], &[("probe", READS)]);

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert_eq!(found, ["size 3 of One", "size 3 of Three", "size 3 of Two"]);
}

#[test]
fn two_rules_reading_an_attribute_evaluate_it_once_per_file() {
    let (catalog, checks) = layer(&[&size(VALUE)], &[("probe", READS), ("other", READS)]);
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };

    let run = world()
        .try_run(
            &catalog,
            &[(&subject, "local/probe"), (&subject, "local/other")],
            json!({}),
        )
        .unwrap();

    let counter = run.timings.attributes["local/size"];
    assert_eq!(counter.evaluations, 1, "two readers, one evaluation");
    assert_eq!(counter.pulls, 2);
    assert_eq!(counter.hits(), 1);
}

/// The attribute `local/fan-in`: how many callers a symbol has.
const FAN_IN: &str = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/fan-in\nspec:\n  subject: symbol\n  field: fan_in\n  description: How many callers a symbol has.\n  value:\n    type: cel\n    expression: 'object.callers.size()'\n";

/// Three functions, `Three` called by `One` and `Two`.
fn world_with_callers() -> World {
    let mut w = world();
    let (one, two, three) = (
        w.func("m", "One", "m/a.ucm"),
        w.func("m", "Two", "m/a.ucm"),
        w.func("m", "Three", "m/a.ucm"),
    );
    w.edge(ReferenceKind::Call, &one, &three);
    w.edge(ReferenceKind::Call, &two, &three);
    w
}

#[test]
fn an_attribute_reading_a_attribute_only_it_needs_is_valued_for_every_reader() {
    let reader = "    where: 'true'\n    message: 'in {{ object.fan_in }} at {{ object.name }}'\n";
    let (catalog, checks) = layer(&[FAN_IN], &[("probe", reader)]);

    let found = messages(&catalog, &checks, &world_with_callers()).unwrap();

    assert_eq!(found, ["in 0 at One", "in 0 at Two", "in 2 at Three"]);
}

#[test]
fn the_value_is_the_same_whichever_rule_reads_it() {
    let narrow = "    where: 'true'\n    message: 'in {{ object.fan_in }} at {{ object.name }}'\n";
    let wide = "    where: 'object.statements >= 0'\n    message: 'in {{ object.fan_in }} at {{ object.name }} of {{ object.callers.size() }}'\n";
    let (narrow_catalog, narrow_checks) = layer(&[FAN_IN], &[("probe", narrow)]);
    let (wide_catalog, wide_checks) = layer(&[FAN_IN], &[("probe", wide)]);
    let w = world_with_callers();

    let narrow = messages(&narrow_catalog, &narrow_checks, &w).unwrap();
    let wide = messages(&wide_catalog, &wide_checks, &w).unwrap();

    let valued = |found: &[String]| -> Vec<String> {
        found
            .iter()
            .map(|m| m.split(" of ").next().unwrap().to_owned())
            .collect()
    };
    assert_eq!(
        valued(&narrow),
        ["in 0 at One", "in 0 at Two", "in 2 at Three"]
    );
    assert_eq!(valued(&narrow), valued(&wide));
}

#[test]
fn an_attribute_block_that_reads_the_rule_is_refused_when_it_is_loaded() {
    let attribute = size("  value:\n    type: cel\n    expression: 'size(request.rule.id)'\n");
    let local = Catalog::from_local(
        BTreeMap::from([("size.yaml".to_owned(), attribute)]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();

    let refused = Checks::new(&lighthouse_test_support::composition(), "local", &local);

    let error = refused.err().expect("refused").to_string();
    assert_eq!(
        error,
        "local/size: `request.rule` is not part of the request"
    );
}

/// A probe `local/probe` that fixes each function by writing the size of its
/// file, over the attribute `local/size` with `extra` after its spec.
fn fixing(extra: &str) -> (Catalog, Checks) {
    let attribute = size(extra);
    let probe = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: symbol, tests: include }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: 'true'\n    message: m\n  fix:\n    safety: unsafe\n    type: cel\n    edits: \"[replace(request.finding.span, string(request.file.size))]\"\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n      fixed: [{ path: a.txt, body: '1' }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let local = Catalog::from_local(
        BTreeMap::from([
            ("size.yaml".to_owned(), attribute),
            ("probe.yaml".to_owned(), probe.to_owned()),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    (catalog, checks)
}

#[test]
fn a_fix_reading_an_attribute_the_language_has_no_value_for_proposes_nothing() {
    let rust_only =
        "  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n";
    let everywhere = "  value:\n    type: cel\n    expression: '1'\n";
    let fixed = |extra: &str| {
        let (catalog, checks) = fixing(extra);
        let subject = Subject {
            plugin: &checks,
            id: "local",
        };
        world()
            .try_fix(&catalog, &subject, "local/probe", json!({}))
            .unwrap()
    };

    let without = fixed(rust_only);
    let with = fixed(everywhere);

    assert_eq!(
        without.finished.diagnostics.len(),
        3,
        "the check reads no attribute: it applies"
    );
    assert!(without.applied.is_empty());
    assert_eq!(
        without
            .declined
            .iter()
            .map(|d| d.reason.as_str())
            .collect::<Vec<_>>(),
        ["the fix proposes no edit"; 3],
        "the fix reads what the language has not: not applicable"
    );
    assert!(
        with.declined
            .iter()
            .all(|d| d.reason != "the fix proposes no edit"),
        "a control: the fix proposes its edit"
    );
}

#[test]
fn a_language_without_a_block_leaves_the_readers_not_applicable() {
    let only_rust =
        "  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n";
    let (catalog, checks) = layer(&[&size(only_rust)], &[("probe", READS)]);

    let found = messages(&catalog, &checks, &world());

    assert_eq!(
        found,
        Err("{\"local/probe: not applicable to go subjects, which have no `size`\"}".to_owned()),
        "no finding and no failure: the run only says what it did not apply to"
    );
}

/// The attributes `local/size`, whose spec ends with `size_value`, and
/// `local/twice`, which reads `size` unless `twice_extra` says what a language
/// does; and a probe that reads `twice`.
fn twice_of_size(size_value: &str, twice_extra: &str) -> (Catalog, Checks) {
    let twice = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/twice\nspec:\n  subject: file\n  field: twice\n  description: d\n  value:\n    type: cel\n    expression: 'request.file.size * 2'\n{twice_extra}"
    );
    let reads = "    where: 'request.file.twice > 0'\n    message: m\n";
    layer(&[&size(size_value), &twice], &[("probe", reads)])
}

const SIZE_EVERYWHERE: &str = "  value:\n    type: cel\n    expression: '1'\n";
const SIZE_IN_RUST: &str =
    "  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n";

#[test]
fn an_attribute_reading_one_that_has_no_value_in_the_language_has_none_either() {
    let (control, control_checks) = twice_of_size(SIZE_EVERYWHERE, "");
    let (catalog, checks) = twice_of_size(SIZE_IN_RUST, "");

    let valued = messages(&control, &control_checks, &world());
    let absent = messages(&catalog, &checks, &world());

    assert_eq!(valued.unwrap().len(), 3, "a control: size has a value");
    assert_eq!(
        absent,
        Err("{\"local/probe: not applicable to go subjects, which have no `twice`\"}".to_owned())
    );
}

#[test]
fn an_attribute_whose_block_for_the_language_reads_no_absent_one_has_a_value() {
    let go_alone =
        "  languages:\n    go:\n      value:\n        type: cel\n        expression: '4'\n";
    let (catalog, checks) = twice_of_size(SIZE_IN_RUST, go_alone);

    let found = messages(&catalog, &checks, &world());

    assert_eq!(found.unwrap().len(), 3, "twice in go reads nothing absent");
}

#[test]
fn a_language_block_replaces_the_default_without_a_merge() {
    let both = format!(
        "{VALUE}  languages:\n    go:\n      value:\n        type: cel\n        expression: '42'\n"
    );
    let (catalog, checks) = layer(&[&size(&both)], &[("probe", READS)]);

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert!(
        found.iter().all(|m| m.starts_with("size 42 of ")),
        "{found:?}"
    );
}

#[test]
fn configuring_only_the_attribute_changes_what_its_readers_find() {
    let (catalog, checks) = layer(&[&size(VALUE)], &[("probe", READS)]);
    let mut w = world();
    let plain = messages(&catalog, &checks, &w).unwrap();
    w.attributes = Some(json!({ "local/size": { "scale": 10 } }));

    let scaled = messages(&catalog, &checks, &w).unwrap();

    assert_eq!(plain[0], "size 3 of One");
    assert_eq!(scaled[0], "size 30 of One");
}

#[test]
fn an_attribute_that_cannot_be_valued_leaves_the_analysis_incomplete_naming_it() {
    let broken = "  value:\n    type: cel\n    expression: 'request.file.symbols[99].name'\n";
    let (catalog, checks) = layer(&[&size(broken)], &[("probe", READS)]);

    let error = messages(&catalog, &checks, &world()).unwrap_err();

    assert!(
        error.contains("local/probe: execution error: attribute `local/size` in `m/a.ucm`")
            && !error.contains("local/probe: local/probe"),
        "{error}"
    );
}

#[test]
fn a_symbol_attribute_is_a_field_of_the_symbol_it_is_read_on() {
    let symbol = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/shout\nspec:\n  subject: symbol\n  field: shout\n  description: The name in capitals.\n  value:\n    type: cel\n    expression: 'object.name.upperAscii()'\n";
    let rule = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: symbol, tests: include }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: 'true'\n    message: '{{ object.shout }}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let local = Catalog::from_local(
        BTreeMap::from([
            ("s.yaml".to_owned(), symbol.to_owned()),
            ("p.yaml".to_owned(), rule.to_owned()),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert_eq!(found, ["ONE", "THREE", "TWO"]);
}

#[test]
fn the_attributes_of_an_example_reach_the_attribute() {
    let reads = "    where: 'request.file.size > 10'\n    message: m\n";
    let attribute = size(&format!(
        "  value:\n    type: cel\n    expression: '{TENFOLD}'\n"
    ));
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/long\nspec:\n  title: Long\n  context: A file is long.\n  scope: {{ subject: file }}\n  requirement: A file MUST NOT be long.\n  severity: error\n  check:\n    type: cel\n    select: file\n{reads}  examples:\n    - name: scaled\n      language: text\n      kind: invalid\n      attributes: {{ local/size: {{ scale: 3 }} }}\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}, {{ line: 1 }}]\n    - name: plain\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let local = Catalog::from_local(
        BTreeMap::from([
            ("size.yaml".to_owned(), attribute),
            ("long.yaml".to_owned(), rule),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let comp = lighthouse_test_support::composition();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let fresh = || {
        let mut registry = lighthouse_test_support::registry();
        lighthouse_checks::with_local(&comp, &mut registry, &catalog).unwrap();
        registry
    };

    let failures = crate::support::tester(fresh, &catalog)
        .language("text")
        .tested(catalog.rule("local/long").unwrap())
        .failures;

    assert!(failures.is_empty(), "{failures:?}");
}

/// The rule `local/plain`, which reads no attribute, next to `local/long`.
const PLAIN: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/plain\nspec:\n  title: Plain\n  context: A file is plain.\n  scope: { subject: file }\n  requirement: A file MUST NOT be plain.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'request.file.lines > 5'\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: \"1\\n2\\n3\\n4\\n5\\n6\\n\" }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";

/// A project over one text file whose rule `local/long` flags a file
/// when `local/size` (`expression`, 10 times `scale` for the bundled one) is
/// over 10, next to `local/plain`, which reads no attribute; run against a
/// cache kept in `cache`, with the project's `attributes` configuration.
fn long(project: &Path, cache: &Path, attributes: &str, expression: &str) -> Run {
    let attribute = size(&format!(
        "  value:\n    type: cel\n    expression: '{expression}'\n"
    ));
    kept(project, cache, &attribute, attributes, None)
}

/// [`long`] over `attribute`, a whole document, whose evaluations may take at
/// most `deadline`.
fn kept(
    project: &Path,
    cache: &Path,
    attribute: &str,
    attributes: &str,
    deadline: Option<std::time::Duration>,
) -> Run {
    beside(
        project,
        cache,
        attribute,
        attributes,
        deadline,
        &[("plain.yaml", PLAIN)],
    )
}

/// [`kept`] with the documents `others` in place of `local/plain`.
fn beside(
    project: &Path,
    cache: &Path,
    attribute: &str,
    attributes: &str,
    deadline: Option<std::time::Duration>,
    others: &[(&str, &str)],
) -> Run {
    let rule = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/long\nspec:\n  title: Long\n  context: A file is long.\n  scope: { subject: file }\n  requirement: A file MUST NOT be long.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'request.file.size > 10'\n    message: m\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      attributes: { local/size: { scale: 3 } }\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let mut files = BTreeMap::from([
        ("size.yaml".to_owned(), attribute.to_owned()),
        ("long.yaml".to_owned(), rule.to_owned()),
    ]);
    files.extend(
        others
            .iter()
            .map(|(name, text)| ((*name).to_owned(), (*text).to_owned())),
    );
    let local = Catalog::from_local(files, &lighthouse_test_support::cel()).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let mut registry = lighthouse_test_support::registry();
    lighthouse_checks::with_local(
        &lighthouse_test_support::composition(),
        &mut registry,
        &catalog,
    )
    .unwrap();
    let config = lighthouse_spec::Config::parse_inline(&format!(
        "plugins = [\"core\", \"local\"]\n[rules]\n\"local/long\" = \"error\"\n\"local/plain\" = \"error\"\n{attributes}"
    ))
    .unwrap();
    let engine = lighthouse_engine::Engine::new(registry, config, &catalog, project)
        .unwrap()
        .with_cache(cache.to_owned(), 1 << 30);
    let engine = match deadline {
        Some(deadline) => engine.with_attribute_deadline(deadline),
        None => engine,
    };
    engine.check(&[], &[]).unwrap()
}

/// A project directory holding the text file `long` is run over, written long
/// enough ago for the graph to tell it from a file changed since.
fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    let text = project.path().join("a.txt");
    std::fs::write(&text, "hello\n").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&text)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    project
}

const TENFOLD: &str = "10 * params.scale";

/// How often `local/size` was evaluated, and how many rules were judged anew
/// and how many were still green.
fn spent(run: &Run) -> (usize, usize, usize) {
    (
        run.timings
            .attributes
            .get("local/size")
            .map_or(0, |counter| counter.evaluations),
        run.timings.findings_run,
        run.timings.findings_green,
    )
}

#[test]
fn configuring_one_attribute_does_not_evaluate_another_with_params_again() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let attribute = size(&format!(
        "  value:\n    type: cel\n    expression: '{TENFOLD}'\n"
    ));
    // `local/plain`, reading a second attribute that has params of its own.
    let other = attribute
        .replace("local/size", "local/other")
        .replace("field: size", "field: other");
    let reader = PLAIN.replace("request.file.lines > 5", "request.file.other > 100");
    let others = [
        ("other.yaml", other.as_str()),
        ("plain.yaml", reader.as_str()),
    ];
    let run = |attributes: &str| {
        beside(
            project.path(),
            cache.path(),
            &attribute,
            attributes,
            None,
            &others,
        )
    };

    let cold = run("");
    let configured = run("[attributes.\"local/size\"]\nparams = { scale = 3 }\n");

    let other = |run: &Run| {
        run.timings
            .attributes
            .get("local/other")
            .map_or(0, |counter| counter.evaluations)
    };
    assert_eq!((spent(&cold), other(&cold)), ((1, 2, 0), 1));
    assert_eq!((spent(&configured), other(&configured)), ((1, 1, 1), 0));
}

#[test]
fn a_warm_graph_judges_again_when_only_the_params_of_the_attribute_change() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let scaled = "[attributes.\"local/size\"]\nparams = { scale = 3 }\n";

    let plain = long(project.path(), cache.path(), "", TENFOLD);
    let configured = long(project.path(), cache.path(), scaled, TENFOLD);
    let again = long(project.path(), cache.path(), "", TENFOLD);

    assert_eq!(
        [plain, configured, again].map(|run| run.diagnostics.len()),
        [0, 1, 0]
    );
}

#[test]
fn a_warm_run_evaluates_again_only_the_attribute_whose_configuration_changed_and_its_readers() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let scaled = "[attributes.\"local/size\"]\nparams = { scale = 3 }\n";

    let cold = long(project.path(), cache.path(), "", TENFOLD);
    let warm = long(project.path(), cache.path(), "", TENFOLD);
    let configured = long(project.path(), cache.path(), scaled, TENFOLD);

    // (evaluations of the attribute, rules judged, rules still green)
    assert_eq!(spent(&cold), (1, 2, 0));
    assert_eq!(spent(&warm), (0, 0, 0));
    assert_eq!(spent(&configured), (1, 1, 1));
}

#[test]
fn a_warm_run_judges_nothing_again_when_the_configuration_sets_a_param_to_its_default() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let default = "[attributes.\"local/size\"]\nparams = { scale = 1 }\n";

    let cold = long(project.path(), cache.path(), "", TENFOLD);
    let same = long(project.path(), cache.path(), default, TENFOLD);

    // (evaluations of the attribute, rules judged, rules still green)
    assert_eq!(spent(&cold), (1, 2, 0));
    assert_eq!(spent(&same), (0, 0, 2));
}

#[test]
fn a_warm_run_evaluates_the_attribute_again_when_only_how_it_is_computed_changes() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());

    let cold = long(project.path(), cache.path(), "", TENFOLD);
    let same = long(project.path(), cache.path(), "", TENFOLD);
    let changed = long(project.path(), cache.path(), "", "20 * params.scale");

    assert_eq!(spent(&cold), (1, 2, 0));
    assert_eq!(spent(&same), (0, 0, 0));
    assert_eq!(spent(&changed), (1, 1, 1));
    assert_eq!(changed.diagnostics.len(), 1);
}

#[test]
fn a_local_rule_reads_the_attributes_of_the_bundled_catalog() {
    let rule = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: { subject: symbol, tests: include }\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: 'true'\n    message: 'groups {{ request.file.layout.groups.size() > 0 }}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }]\n    - name: good\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let local = Catalog::from_local(
        BTreeMap::from([("probe.yaml".to_owned(), rule.to_owned())]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &catalog).unwrap();

    let found = messages(&catalog, &checks, &world()).unwrap();

    assert_eq!(found, ["groups true", "groups true", "groups true"]);
}

#[test]
fn a_fix_reads_the_attributes_with_the_params_of_its_example() {
    let attribute = size(&format!(
        "  value:\n    type: cel\n    expression: '{TENFOLD}'\n"
    ));
    let rule = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/long\nspec:\n  title: Long\n  context: A file is long.\n  scope: { subject: file }\n  requirement: A file MUST NOT be long.\n  severity: error\n  check:\n    type: cel\n    select: file\n    where: 'request.file.size > 10 && object.lines == 1'\n    message: m\n  fix:\n    safety: unsafe\n    type: cel\n    edits: \"[replace(request.finding.span, request.file.size == 30 ? 'ok\\\\n' : 'wrong\\\\n')]\"\n  examples:\n    - name: scaled\n      language: text\n      kind: invalid\n      attributes: { local/size: { scale: 3 } }\n      files: [{ path: a.txt, body: x }]\n      expect: [{ line: 1 }, { line: 1 }]\n      fixed: [{ path: a.txt, body: \"ok\\nx\" }]\n    - name: plain\n      language: text\n      kind: valid\n      files: [{ path: a.txt, body: x }]\n";
    let local = Catalog::from_local(
        BTreeMap::from([
            ("size.yaml".to_owned(), attribute),
            ("long.yaml".to_owned(), rule.to_owned()),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let comp = lighthouse_test_support::composition();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let fresh = || {
        let mut registry = lighthouse_test_support::registry();
        lighthouse_checks::with_local(&comp, &mut registry, &catalog).unwrap();
        registry
    };

    let failures = crate::support::tester(fresh, &catalog)
        .language("text")
        .tested(catalog.rule("local/long").unwrap())
        .failures;

    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn what_outlasts_the_deadline_is_incomplete_and_is_done_again_with_more_time() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let attribute = &size("  value:\n    type: cel\n    expression: '20'\n");

    let late = kept(
        project.path(),
        cache.path(),
        attribute,
        "",
        Some(std::time::Duration::ZERO),
    );
    let timely = kept(project.path(), cache.path(), attribute, "", None);

    let reasons: Vec<&str> = late.incomplete.iter().map(|i| i.reason.as_str()).collect();
    assert_eq!(
        reasons,
        [
            "local/long: attribute `local/size` in `a.txt`: it took more than 0s",
            "local/plain: `a.txt`: it took more than 0s",
        ]
    );
    assert!(timely.incomplete.is_empty(), "{:?}", timely.incomplete);
    assert_eq!(timely.diagnostics.len(), 1);
}

#[test]
fn a_rule_over_the_whole_project_has_no_deadline() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let modules = PLAIN
        .replace("subject: file", "subject: module")
        .replace("select: file", "select: module")
        .replace("request.file.lines > 5", "object.name == ''none''");

    let run = beside(
        project.path(),
        cache.path(),
        &size("  value:\n    type: cel\n    expression: '20'\n"),
        "",
        Some(std::time::Duration::ZERO),
        &[("plain.yaml", &modules)],
    );

    let late: Vec<&str> = run.incomplete.iter().map(|i| i.reason.as_str()).collect();
    assert_eq!(late.len(), 1, "{late:?}");
    assert!(late[0].starts_with("local/long: "), "{late:?}");
}

#[test]
fn a_warm_run_values_an_attribute_again_when_a_block_is_added_for_a_language_that_had_none() {
    let (project, cache) = (project(), tempfile::tempdir().unwrap());
    let document = |languages: &str| size(&format!("  languages:\n{languages}"));
    let block = |language: &str| {
        format!("    {language}:\n      value:\n        type: cel\n        expression: '20'\n")
    };

    let without = kept(
        project.path(),
        cache.path(),
        &document(&block("rust")),
        "",
        None,
    );
    let with = kept(
        project.path(),
        cache.path(),
        &document(&format!("{}{}", block("rust"), block("text"))),
        "",
        None,
    );

    assert_eq!(without.diagnostics.len(), 0);
    assert_eq!(with.diagnostics.len(), 1);
}

/// The line of the one function `run` of a world whose caller, in a test file
/// no rule of a plain scope judges, is flagged when `local/scaled` (its param
/// `scale`, 1 by default) reads `scale` there.
fn scaled_at_the_caller(world: &mut World, scale: u32) -> Vec<String> {
    let attribute = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/scaled\nspec:\n  subject: symbol\n  field: scaled\n  description: The scale in force.\n  params:\n    properties:\n      scale: { type: integer, default: 1, description: A factor. }\n  value:\n    type: cel\n    expression: 'params.scale'\n";
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: file }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: 'object.callers.exists(c, c.scaled == {scale})'\n    message: '{{{{ object.name }}}}'\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n"
    );
    let local = Catalog::from_local(
        BTreeMap::from([
            ("scaled.yaml".to_owned(), attribute.to_owned()),
            ("probe.yaml".to_owned(), rule),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let checks = Checks::new(&lighthouse_test_support::composition(), "local", &local).unwrap();
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    messages(&catalog, &checks, world).unwrap()
}

/// A world whose function `run` is called from a test file only.
fn called_from_a_test() -> World {
    let mut w = World::default();
    w.files.insert("m/a_test.ucm".to_owned(), false);
    let run = w.func("m", "run", "m/a.ucm");
    let caller = w.func("m", "check", "m/a_test.ucm");
    w.edge(ReferenceKind::Call, &caller, &run);
    w
}

#[test]
fn the_params_of_the_project_reach_an_attribute_of_a_file_no_rule_judges() {
    let mut w = called_from_a_test();
    w.attributes = Some(json!({ "local/scaled": { "scale": 3 } }));

    assert_eq!(scaled_at_the_caller(&mut w, 3), ["run"]);
}

#[test]
fn an_attribute_takes_the_params_of_the_file_it_is_valued_at() {
    let mut w = called_from_a_test();
    w.overrides = vec![
        (
            "m/a.ucm".to_owned(),
            json!({ "local/scaled": { "scale": 7 } }),
        ),
        (
            "m/a_test.ucm".to_owned(),
            json!({ "local/scaled": { "scale": 5 } }),
        ),
    ];

    assert_eq!(scaled_at_the_caller(&mut w, 5), ["run"]);
    assert!(scaled_at_the_caller(&mut w, 7).is_empty());
}
