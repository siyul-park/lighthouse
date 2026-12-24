//! Findings as queries: the configuration of a rule, what it found, and the
//! runtime a graph runs it with.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use lighthouse_graph::{Graph, Options as GraphOptions};
use lighthouse_model::{
    Diagnostic, Fingerprint, Params, Position, RunScope, Severity, Span, ucm::Applicability,
};
use lighthouse_plugin::{
    COMMAND, CheckConfig, Checker, CheckerManifest, Context, Directives, Error, FINDINGS, Findings,
    Judging, NoModels, Plugin, PluginManifest, Queries, Registry, Runtime, THIS_RUN, Workspace,
    judge, quiet_report, run_batches, set_check_config, set_run, state_report,
};

const RULE: &str = "t/found";
const UNFINISHED: &str = "t/unfinished";

struct Found(CheckerManifest);

impl Found {
    fn new() -> Self {
        Self(CheckerManifest {
            id: RULE.to_owned(),
            uid: None,
            severity: Severity::Warn,
            scope: RunScope::Project,
            description: String::new(),
            docs: String::new(),
            capabilities: Vec::new(),
            applicability: Applicability::default(),
            digest: Some("1".to_owned()),
            tools: Vec::new(),
        })
    }
}

impl Checker for Found {
    fn manifest(&self) -> &CheckerManifest {
        &self.0
    }
    fn validate(&self, _: &Params) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Params) -> Result<Vec<Diagnostic>, Error> {
        Ok(vec![Diagnostic::new(
            RULE,
            Severity::Warn,
            "found".to_owned(),
            Path::new("a.txt"),
            Span {
                start: Position { line: 1, col: 1 },
                end: Position { line: 1, col: 1 },
            },
            Fingerprint::new(RULE, "a.txt", ""),
        )])
    }
}

/// Counts the runs of its program over a batch.
struct Batching(CheckerManifest, AtomicUsize);

impl Checker for Batching {
    fn manifest(&self) -> &CheckerManifest {
        &self.0
    }
    fn validate(&self, _: &Params) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Params) -> Result<Vec<Diagnostic>, Error> {
        Ok(Vec::new())
    }
    fn batches(&self) -> bool {
        true
    }
    fn batch(
        &self,
        _: &Context,
        _: &Params,
        _: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, Error> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(BTreeMap::new())
    }
}

/// Never finishes, and counts the runs that found so.
struct Unfinished(CheckerManifest, Arc<AtomicUsize>);

impl Checker for Unfinished {
    fn manifest(&self) -> &CheckerManifest {
        &self.0
    }
    fn validate(&self, _: &Params) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Params) -> Result<Vec<Diagnostic>, Error> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Err(Error::Incomplete("no tool".to_owned()))
    }
}

struct Bundle(PluginManifest, Arc<AtomicUsize>);

impl Plugin for Bundle {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn checkers(&self) -> Vec<Box<dyn Checker>> {
        let mut unfinished = Found::new().0;
        unfinished.id = UNFINISHED.to_owned();
        vec![
            Box::new(Found::new()),
            Box::new(Unfinished(unfinished, self.1.clone())),
        ]
    }
}

fn registry(runs: Arc<AtomicUsize>) -> Arc<Registry> {
    let mut registry = Registry::default();
    registry
        .register(&Bundle(
            PluginManifest {
                id: "t".to_owned(),
                version: "0".to_owned(),
            },
            runs,
        ))
        .unwrap();
    Arc::new(registry)
}

fn nothing(_: &Graph, _: &str) -> Result<Arc<Option<String>>, lighthouse_graph::Error> {
    Ok(Arc::new(None))
}

fn not_overlaid(_: &Graph, _: &str) -> Result<Option<String>, lighthouse_graph::Error> {
    Ok(None)
}

fn graph() -> Graph {
    graph_counting(Arc::default())
}

/// A graph whose unfinished rule counts its runs in `runs`.
fn graph_counting(runs: Arc<AtomicUsize>) -> Graph {
    let runtime = Runtime::new(registry(runs), (nothing, not_overlaid), Workspace::new(""));
    Graph::in_memory(GraphOptions::default().data(Arc::new(runtime))).unwrap()
}

fn config(params: &str) -> CheckConfig {
    let params: Params = serde_json::from_str(params).unwrap();
    CheckConfig::of(&params, Applicability::default(), "env".to_owned())
}

#[test]
fn judged_of() {
    let found = config(r#"{"max":3}"#);

    assert_eq!(found.params, r#"{"max":3}"#);
    assert_eq!(found.environment, "env");
}

#[test]
fn judged_variant() {
    let a = config(r#"{"max":3}"#);
    let b = CheckConfig {
        environment: "other".to_owned(),
        ..a.clone()
    };

    assert_eq!(a.variant(), b.variant());
    assert_ne!(a.variant(), config(r#"{"max":4}"#).variant());
}

#[test]
fn findings_diagnostics() {
    let none = Findings::default();
    assert!(none.diagnostics().is_err());

    let some = Findings {
        found: "[]".to_owned(),
        notices: Vec::new(),
    };
    assert!(some.diagnostics().unwrap().is_empty());
}

#[test]
fn annotations_of() {
    let directives = Directives::default();
    assert!(directives.of(Path::new("a")).is_none());

    directives.insert(PathBuf::from("a"), Vec::new());
    assert_eq!(directives.of(Path::new("a")), Some(Vec::new()));
}

#[test]
fn attribute_counter_hits() {
    let counter = lighthouse_plugin::AttributeCounter {
        evaluations: 2,
        pulls: 5,
        ..Default::default()
    };
    let unasked = lighthouse_plugin::AttributeCounter {
        evaluations: 2,
        ..Default::default()
    };

    assert_eq!(counter.hits(), 3);
    assert_eq!(unasked.hits(), 0);
}

#[test]
fn runtime_of() {
    assert!(Runtime::of(&graph()).is_ok());

    let bare = Graph::in_memory(GraphOptions::default()).unwrap();
    assert!(Runtime::of(&bare).is_err());
}

#[test]
fn runtime_registry() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();

    assert!(runtime.registry().checker(RULE).is_some());
}

#[test]
fn runtime_workspace() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();

    assert_eq!(runtime.workspace().root, Workspace::new("").root);
}

#[test]
fn runtime_text() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();

    assert!(runtime.text(&graph, "a.toy").unwrap().is_none());
}

#[test]
fn queries_answer_the_kinds_of_the_graph() {
    let graph = graph();

    assert!(lighthouse_plugin::queries(&graph).is_ok());
}

/// Judges a rule that cannot finish, and says why it did not.
fn unfinished(graph: &Graph) -> String {
    let judging = Judging {
        models: &NoModels,
        directives: &Directives::default(),
        workspace: None,
        documents: &lighthouse_plugin::NO_DOCUMENTS,
    };
    judge(graph, UNFINISHED, "", &config("{}"), &judging)
        .unwrap_err()
        .to_string()
}

#[test]
fn runtime_answers() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();
    assert!(runtime.answers().is_empty());

    unfinished(&graph);

    let answers: Vec<_> = runtime.answers().into_values().collect();
    assert_eq!(answers, [Err("no tool".to_owned())]);
}

#[test]
fn runtime_forget_asked() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();
    unfinished(&graph);

    runtime.forget_asked();

    assert!(runtime.answers().is_empty());
}

#[test]
fn runtime_repeat_failures() {
    let runs = Arc::new(AtomicUsize::new(0));
    let graph = graph_counting(runs.clone());
    let runtime = Runtime::of(&graph).unwrap();
    let first = unfinished(&graph);

    runtime.repeat_failures();

    assert_eq!(unfinished(&graph), first);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    unfinished(&graph);
    assert_eq!(runs.load(Ordering::SeqCst), 2, "once");
}

#[test]
fn runtime_take_times() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();

    assert!(runtime.take_times().is_empty());
}

#[test]
fn runtime_count_attribute() {
    let runtime = runtime();

    runtime.count_attribute("a/b", |counter| counter.pulls += 1);
    runtime.count_attribute("a/b", |counter| counter.pulls += 1);
    runtime.count_attribute("a/c", |counter| counter.evaluations += 1);

    let counted = runtime.take_attributes();
    assert_eq!(counted["a/b"].pulls, 2);
    assert_eq!(counted["a/c"].evaluations, 1);
}

#[test]
fn runtime_take_attributes() {
    let runtime = runtime();
    runtime.count_attribute("a/b", |counter| counter.nodes += 4);

    let first = runtime.take_attributes();
    let second = runtime.take_attributes();

    assert_eq!(first["a/b"].nodes, 4);
    assert!(second.is_empty());
}

#[test]
fn set_check_config_names_the_variant() {
    let mut graph = graph();
    let found = config("{}");

    let variant = set_check_config(&mut graph, RULE, found.clone()).unwrap();

    assert_eq!(variant, found.variant());
}

#[test]
fn judge_runs_the_rule() {
    let mut graph = graph();
    let found = config("{}");
    set_check_config(&mut graph, RULE, found.clone()).unwrap();
    let directives = Directives::default();

    let said = judge(
        &graph,
        RULE,
        "",
        &found,
        &Judging {
            models: &NoModels,
            directives: &directives,
            workspace: None,
            documents: &lighthouse_plugin::NO_DOCUMENTS,
        },
    )
    .unwrap();

    assert_eq!(said.diagnostics().unwrap().len(), 1);
    let node = graph
        .query(
            &FINDINGS,
            &(RULE.to_owned(), String::new(), found.variant()),
        )
        .unwrap();
    assert_eq!(node.found, said.found);
}

#[test]
fn run_batches_runs_one_program_over_the_stale_batches_of_a_rule() {
    let rule = Arc::new(Batching(Found::new().0, AtomicUsize::new(0)));
    let mut registry = Registry::default();
    registry
        .register(&Shared(
            PluginManifest {
                id: "t".to_owned(),
                version: "0".to_owned(),
            },
            rule.clone(),
        ))
        .unwrap();
    let runtime = Runtime::new(
        Arc::new(registry),
        (nothing, not_overlaid),
        Workspace::new(""),
    );
    let mut graph = Graph::in_memory(GraphOptions::default().data(Arc::new(runtime))).unwrap();
    let found = config("{}");
    let variant = set_check_config(&mut graph, RULE, found).unwrap();
    let wanted = vec![
        (RULE.to_owned(), variant.clone(), vec!["a".to_owned()]),
        (RULE.to_owned(), variant, vec!["b".to_owned()]),
    ];

    run_batches(&graph, wanted.clone()).unwrap();

    assert_eq!(rule.1.load(Ordering::SeqCst), 1);
    for key in &wanted {
        assert!(graph.query(&COMMAND, key).unwrap().answered.is_empty());
    }
    assert_eq!(
        rule.1.load(Ordering::SeqCst),
        1,
        "the nodes took the answer"
    );
}

/// The rule the test counts the runs of, given to a registry.
struct Shared(PluginManifest, Arc<Batching>);

struct Delegate(Arc<Batching>);

impl Checker for Delegate {
    fn manifest(&self) -> &CheckerManifest {
        self.0.manifest()
    }
    fn validate(&self, params: &Params) -> Result<(), Error> {
        self.0.validate(params)
    }
    fn check(&self, ctx: &Context, params: &Params) -> Result<Vec<Diagnostic>, Error> {
        self.0.check(ctx, params)
    }
    fn batches(&self) -> bool {
        true
    }
    fn batch(
        &self,
        ctx: &Context,
        params: &Params,
        files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, Error> {
        self.0.batch(ctx, params, files)
    }
}

impl Plugin for Shared {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn checkers(&self) -> Vec<Box<dyn Checker>> {
        vec![Box::new(Delegate(self.1.clone()))]
    }
}

/// A graph that does not run green nodes again to check them: a report that
/// is answered from its first dependencies is not one it can check.
fn unverified() -> Graph {
    let runtime = Runtime::new(
        registry(Arc::default()),
        (nothing, not_overlaid),
        Workspace::new(""),
    );
    let options = GraphOptions {
        verify: 0,
        ..GraphOptions::default()
    };
    Graph::in_memory(options.data(Arc::new(runtime))).unwrap()
}

#[test]
fn state_report_keeps_the_body_that_quiet_report_gives() {
    let mut graph = unverified();
    let variant = set_check_config(&mut graph, RULE, config("{}")).unwrap();
    set_run(&mut graph, "one".to_owned()).unwrap();
    assert_eq!(quiet_report(&graph, "all").unwrap(), None);

    let reads = vec![(RULE.to_owned(), String::new(), variant)];
    state_report(&graph, "all", (reads, "body".to_owned())).unwrap();

    assert_eq!(
        quiet_report(&graph, "all").unwrap().as_deref(),
        Some("body")
    );
    assert_eq!(quiet_report(&graph, "other").unwrap(), None);
}

#[test]
fn set_run_to_another_state_leaves_no_report_to_give() {
    let mut graph = unverified();
    set_run(&mut graph, "one".to_owned()).unwrap();
    state_report(&graph, "all", (Vec::new(), "body".to_owned())).unwrap();

    set_run(&mut graph, "one".to_owned()).unwrap();
    assert!(quiet_report(&graph, "all").unwrap().is_some());
    set_run(&mut graph, "two".to_owned()).unwrap();
    assert_eq!(quiet_report(&graph, "all").unwrap(), None);
}

#[test]
fn judged_with_attributes() {
    let plain = config(r#"{"max":3}"#);
    let set = |params: &str| {
        plain
            .clone()
            .with_attributes(std::collections::BTreeMap::from([(
                "design/layout".to_owned(),
                serde_json::from_str::<Params>(params).unwrap(),
            )]))
    };

    // A rule that reads no attribute is judged and named as it was.
    assert_eq!(plain.attributes, Default::default());
    assert!(
        !serde_json::to_string(&plain)
            .unwrap()
            .contains("attributes")
    );
    assert_eq!(
        plain.variant(),
        plain.clone().with_attributes(Default::default()).variant()
    );
    // What the project sets of an attribute moves the variant of its readers.
    assert_ne!(plain.variant(), set("{}").variant());
    assert_ne!(
        set(r#"{"blocks":"kind"}"#).variant(),
        set(r#"{"blocks":"type"}"#).variant()
    );
    // The attributes are named by their params as JSON.
    let mut hash = lighthouse_protocol::hash::Hasher::new();
    hash.update(br#"{"max":3}"#);
    hash.update(format!("{:?}", Applicability::default()).as_bytes());
    hash.update(br#"{"design/layout":{"blocks":"kind"}}"#);
    assert_eq!(set(r#"{"blocks":"kind"}"#).variant(), hash.hex());
}

fn runtime() -> Runtime {
    Runtime::new(
        registry(Arc::default()),
        (nothing, not_overlaid),
        Workspace::new(""),
    )
}
