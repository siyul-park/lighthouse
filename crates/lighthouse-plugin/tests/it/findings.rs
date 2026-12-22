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
    Diagnostic, Fingerprint, Options, Position, RunScope, Severity, Span, ucm::Applicability,
};
use lighthouse_plugin::{
    Analyzer, AnalyzerContext, AnalyzerManifest, COMMAND, CheckConfig, Context, Directives, Error,
    FINDINGS, Findings, Judging, NoModels, Plugin, PluginManifest, Queries, Registry, Rule,
    RuleManifest, Runtime, THIS_RUN, Workspace, judge, quiet_report, run_batches, set_check_config,
    set_run, state_report,
};
use serde_json::Value;

const RULE: &str = "t/found";

struct Found(RuleManifest);

impl Found {
    fn new() -> Self {
        Self(RuleManifest {
            id: RULE.to_owned(),
            uid: None,
            severity: Severity::Warn,
            scope: RunScope::Project,
            description: String::new(),
            docs: String::new(),
            analyzers: Vec::new(),
            capabilities: Vec::new(),
            applicability: Applicability::default(),
            revision: Some("1".to_owned()),
            tools: Vec::new(),
        })
    }
}

impl Rule for Found {
    fn manifest(&self) -> &RuleManifest {
        &self.0
    }
    fn validate(&self, _: &Options) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Options) -> Result<Vec<Diagnostic>, Error> {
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
struct Batching(RuleManifest, AtomicUsize);

impl Rule for Batching {
    fn manifest(&self) -> &RuleManifest {
        &self.0
    }
    fn validate(&self, _: &Options) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Options) -> Result<Vec<Diagnostic>, Error> {
        Ok(Vec::new())
    }
    fn batches(&self) -> bool {
        true
    }
    fn batch(
        &self,
        _: &Context,
        _: &Options,
        _: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, Error> {
        self.1.fetch_add(1, Ordering::SeqCst);
        Ok(BTreeMap::new())
    }
}

struct Counting(AnalyzerManifest);

impl Analyzer for Counting {
    fn manifest(&self) -> &AnalyzerManifest {
        &self.0
    }
    fn run(&self, _: &AnalyzerContext) -> Result<Value, Error> {
        Ok(Value::Null)
    }
}

struct Bundle(PluginManifest);

impl Plugin for Bundle {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn analyzers(&self) -> Vec<Box<dyn Analyzer>> {
        vec![Box::new(Counting(AnalyzerManifest {
            id: "t/count".to_owned(),
            requires: Vec::new(),
            scope: RunScope::Project,
        }))]
    }
    fn rules(&self) -> Vec<Box<dyn Rule>> {
        vec![Box::new(Found::new())]
    }
}

fn registry() -> Arc<Registry> {
    let mut registry = Registry::default();
    registry
        .register(&Bundle(PluginManifest {
            id: "t".to_owned(),
            version: "0".to_owned(),
        }))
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
    let runtime = Runtime::new(registry(), (nothing, not_overlaid), Workspace::new(""));
    Graph::in_memory(GraphOptions::default().data(Arc::new(runtime))).unwrap()
}

fn config(options: &str) -> CheckConfig {
    let options: Options = serde_json::from_str(options).unwrap();
    CheckConfig::of(&options, Applicability::default(), "env".to_owned())
}

#[test]
fn judged_of() {
    let found = config(r#"{"max":3}"#);

    assert_eq!(found.options, r#"{"max":3}"#);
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
fn registry_analyzer() {
    let registry = registry();

    assert!(registry.analyzer("t/count").is_some());
    assert!(registry.analyzer("t/none").is_none());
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
fn runtime_with_attribute_deadline() {
    let deadline = std::time::Duration::from_millis(5);

    let runtime = runtime().with_attribute_deadline(deadline);

    assert_eq!(runtime.attribute_deadline(), deadline);
}

#[test]
fn runtime_attribute_deadline() {
    assert_eq!(
        runtime().attribute_deadline(),
        lighthouse_plugin::DEFAULT_ATTRIBUTE_DEADLINE
    );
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

    assert!(runtime.registry().analyzer("t/count").is_some());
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

#[test]
fn take_unkept() {
    let graph = graph();
    let runtime = Runtime::of(&graph).unwrap();
    assert!(!runtime.take_unkept());

    lighthouse_plugin::queries(&graph)
        .unwrap()
        .pull(THIS_RUN.name(), "")
        .unwrap();

    assert!(runtime.take_unkept());
    assert!(!runtime.take_unkept());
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

impl Rule for Delegate {
    fn manifest(&self) -> &RuleManifest {
        self.0.manifest()
    }
    fn validate(&self, options: &Options) -> Result<(), Error> {
        self.0.validate(options)
    }
    fn check(&self, ctx: &Context, options: &Options) -> Result<Vec<Diagnostic>, Error> {
        self.0.check(ctx, options)
    }
    fn batches(&self) -> bool {
        true
    }
    fn batch(
        &self,
        ctx: &Context,
        options: &Options,
        files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, Error> {
        self.0.batch(ctx, options, files)
    }
}

impl Plugin for Shared {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn rules(&self) -> Vec<Box<dyn Rule>> {
        vec![Box::new(Delegate(self.1.clone()))]
    }
}

/// A graph that does not run green nodes again to check them: a report that
/// is answered from its first dependencies is not one it can check.
fn unverified() -> Graph {
    let runtime = Runtime::new(registry(), (nothing, not_overlaid), Workspace::new(""));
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
                serde_json::from_str::<Options>(params).unwrap(),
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
    Runtime::new(registry(), (nothing, not_overlaid), Workspace::new(""))
}
