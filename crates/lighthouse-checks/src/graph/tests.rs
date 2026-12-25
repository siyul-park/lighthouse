//! The attributes of the graph against the attributes of a merge: after every edit of a
//! random sequence, each subject's attribute is what the builder makes of the same
//! fragments merged into a project.

use std::collections::BTreeSet;

use super::kinds::{CONVENTIONS, Conventions, MEASURED, Pull, READS};
use crate::{
    local::Local,
    native::{Data, NATIVE, Natives, attribute_key, class_of},
};
use lighthouse_graph::{Durability, Graph, Options, digest};
use lighthouse_model::ucm::{Comment, Host};
use lighthouse_model::{
    Position, Span,
    ucm::{
        CodeModel, File, Fragment, FunctionSummary, Module, Node, Place, Project, Reference,
        ReferenceKind, Resolution, Symbol, SymbolId, SymbolKind, Visibility,
    },
};
use lighthouse_spec::{Content, OVERLAY, SubjectKind};
use std::sync::Arc;

use lighthouse_plugin::{Queries, Reads, Registry, Runtime, Workspace};

/// The kinds the attributes are keyed by.
const SYMBOL: SubjectKind = SubjectKind::Symbol;
const FUNCTION: SubjectKind = SubjectKind::Function;
const TEST: SubjectKind = SubjectKind::Test;
const COMMENT: SubjectKind = SubjectKind::Comment;

struct Rng(u64);

impl Rng {
    fn next(&mut self, below: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % below as u64) as usize
    }
}

fn at(line: u32) -> Span {
    Span {
        start: Position { line, col: 1 },
        end: Position { line, col: 9 },
    }
}

/// What a file declares: functions, the methods of one type, a test, the
/// calls they make by target and the modules it imports.
#[derive(Clone, Default)]
struct Spec {
    language: &'static str,
    module: String,
    functions: Vec<String>,
    methods: Vec<String>,
    tested: bool,
    calls: Vec<(String, String)>,
    imports: Vec<String>,
    shift: u32,
    bulk: u32,
}

impl Spec {
    fn path(&self, at: usize) -> String {
        format!("p{at}.{}", if self.language == "go" { "go" } else { "rs" })
    }

    fn fragment(&self, path: &str) -> Fragment {
        let id = |name: &str, kind| SymbolId::new(&self.module, &[], name, kind);
        // Each module has its own type name: exported types of one name are
        // related to each other.
        let owner = format!("T{}", self.module);
        let ty = id(&owner, SymbolKind::Type);
        let mut symbols = Vec::new();
        let mut places = Vec::new();
        let mut functions = Vec::new();
        let mut line = self.shift;
        let mut push = |symbol: Symbol| {
            line += 1;
            places.push(Place::new(symbol.id.clone(), at(line)));
            symbols.push(symbol);
        };
        for name in &self.functions {
            let id = id(name, SymbolKind::Function);
            functions.push(summary(id.clone()));
            push(Symbol::new(
                id,
                SymbolKind::Function,
                Visibility::Private,
                path.into(),
                name.clone(),
            ));
        }
        if !self.methods.is_empty() {
            push(Symbol::new(
                ty.clone(),
                SymbolKind::Type,
                Visibility::Public,
                path.into(),
                owner.clone(),
            ));
        }
        for name in &self.methods {
            let id = SymbolId::new(&self.module, &[&owner], name, SymbolKind::Method);
            functions.push(summary(id.clone()));
            push(Symbol {
                owner: Some(ty.clone()),
                ..Symbol::new(
                    id,
                    SymbolKind::Method,
                    Visibility::Public,
                    path.into(),
                    name.clone(),
                )
            });
        }
        if self.tested {
            let test = id("test_a", SymbolKind::Test);
            functions.push(summary(test.clone()));
            push(Symbol::new(
                test,
                SymbolKind::Test,
                Visibility::Private,
                path.into(),
                "test_a",
            ));
        }
        let call = |from: &str, to: &str| Reference {
            kind: ReferenceKind::Call,
            from: Node::Symbol(id(from, SymbolKind::Function)),
            to: lighthouse_model::ucm::Target::Path(to.to_owned()),
            resolution: Resolution::Syntactic,
            span: at(50 + self.shift),
            when: Default::default(),
            external: false,
            arguments: Vec::new(),
        };
        let mut references: Vec<Reference> = self.calls.iter().map(|(f, t)| call(f, t)).collect();
        references.extend(self.imports.iter().map(|to| Reference {
            kind: ReferenceKind::Import,
            from: Node::Module(self.module.clone()),
            to: lighthouse_model::ucm::Target::Path(to.clone()),
            resolution: Resolution::Syntactic,
            span: at(1),
            when: Default::default(),
            external: false,
            arguments: Vec::new(),
        }));
        Fragment {
            files: vec![File {
                path: path.into(),
                language: self.language.to_owned(),
                generated: false,
                test: false,
                attributes: Default::default(),
                ..Default::default()
            }],
            modules: vec![Module {
                path: self.module.clone(),
                name: None,
                test_of: None,
                language: None,
                example: false,
            }],
            symbols,
            places,
            functions: functions
                .into_iter()
                .map(|f| FunctionSummary {
                    statements: f.statements + self.bulk,
                    ..f
                })
                .collect(),
            references,
            ..Fragment::default()
        }
    }
}

fn summary(symbol: SymbolId) -> FunctionSummary {
    FunctionSummary {
        symbol,
        max_nesting: 0,
        statements: 1,
        top_level: 1,
        params: 0,
        returns: 0,
        flow: Vec::new(),
        forwards_to: None,
        signature: Default::default(),
        events: Vec::new(),
        constructs: false,
    }
}

fn spec(module: &str, functions: &[&str]) -> Spec {
    Spec {
        language: "rust",
        module: module.to_owned(),
        functions: functions.iter().map(|f| (*f).to_owned()).collect(),
        ..Spec::default()
    }
}

fn random(rng: &mut Rng, specs: &mut Vec<Spec>) {
    let at = rng.next(specs.len());
    let names = ["x", "y", "z", "w"];
    let name = names[rng.next(names.len())].to_owned();
    let target = format!("m{}::{}", rng.next(5), names[rng.next(names.len())]);
    match rng.next(14) {
        0 => specs[at].shift += 1,
        1 => {
            if !specs[at].functions.contains(&name) {
                specs[at].functions.push(name);
            }
        }
        2 => {
            specs[at].functions.retain(|f| *f != name);
            specs[at].calls.retain(|(from, _)| *from != name);
        }
        3 => {
            if let Some(from) = specs[at].functions.first().cloned() {
                specs[at].calls.push((from, target));
            }
        }
        4 => {
            specs[at].calls.pop();
        }
        5 => specs[at].imports.push(format!("m{}", rng.next(5))),
        6 => {
            specs[at].imports.pop();
        }
        7 => {
            if !specs[at].methods.contains(&name) {
                specs[at].methods.push(name);
            }
        }
        8 => {
            specs[at].methods.retain(|m| *m != name);
        }
        9 => specs[at].tested = !specs[at].tested,
        10 => {
            let module = format!("m{}", rng.next(5));
            specs.push(spec(&module, &[&name]));
        }
        11 if specs.len() > 2 => {
            specs.remove(at);
        }
        _ => {
            specs[at].language = if specs[at].language == "go" {
                "rust"
            } else {
                "go"
            }
        }
    }
}

/// Every field an attribute can carry, for every kind of subject.
fn everything() -> Reads {
    Reads {
        dynamic: true,
        related: vec![lighthouse_plugin::Level {
            dynamic: true,
            ..Default::default()
        }],
        ..Reads::default()
    }
}

/// What the graph runs: no rule, over files that have no text.
fn runtime() -> Arc<Runtime> {
    Arc::new(Runtime::new(
        Arc::new(Registry::default()),
        (|_, _| Ok(Arc::new(None)), |_, _| Ok(None)),
        Workspace::new(""),
    ))
}

fn fragments(specs: &[Spec]) -> Vec<Fragment> {
    specs
        .iter()
        .enumerate()
        .map(|(at, spec)| spec.fragment(&spec.path(at)))
        .collect()
}

#[test]
fn the_attribute_of_a_subject_is_what_the_builder_makes_of_a_merge_after_every_edit() {
    let ws = Workspace::new(".");
    let (mut compared, mut present) = (0, 0);
    for seed in 1..=4 {
        let mut rng = Rng(seed * 7919);
        let mut specs: Vec<Spec> = (0..5)
            .map(|n| {
                let mut s = spec(&format!("m{n}"), &["x", "y"]);
                s.methods = vec!["x".to_owned(), "y".to_owned()];
                s.tested = n % 2 == 0;
                s
            })
            .collect();
        specs[0].calls.push(("x".to_owned(), "m1::y".to_owned()));
        specs[2].calls.push(("y".to_owned(), "x".to_owned()));
        let mut graph = Graph::in_memory(Options::default().data(runtime())).unwrap();
        graph
            .set_input(
                &READS,
                &class_of(&everything()),
                everything(),
                Durability::Stable,
            )
            .unwrap();
        graph
            .set_input(
                &CONVENTIONS,
                &(),
                Conventions::default(),
                Durability::Stable,
            )
            .unwrap();
        for step in 0..30 {
            random(&mut rng, &mut specs);
            let parts = fragments(&specs);
            Host::set_units(&mut graph, &parts).unwrap();
            let project = Project::merge(parts);
            let local = Local::new(&project, &ws, [everything(), everything(), everything()]);
            let pull = Pull::new(&graph);
            let files: BTreeSet<String> = project
                .files()
                .map(|f| f.path.to_string_lossy().into_owned())
                .collect();
            for file in files {
                for kind in [SYMBOL, FUNCTION, TEST] {
                    let key = attribute_key(kind, &class_of(&everything()), &file);
                    let want = local.pull(NATIVE, &key).unwrap();
                    let got = pull.pull(NATIVE, &key).unwrap();
                    let (want, got) = (
                        want.downcast::<Natives>().unwrap(),
                        got.downcast::<Natives>().unwrap(),
                    );
                    for symbol in project.symbols_in(file.as_ref()) {
                        let id = symbol.id.as_str();
                        let (want, got) = (want.get(id).unwrap(), got.get(id).unwrap());
                        assert_eq!(
                            got.native(),
                            want.native(),
                            "seed {seed} step {step} {kind} {id:?}"
                        );
                        compared += 1;
                        present += usize::from(got.native().is_some());
                    }
                }
            }
        }
    }
    assert!(compared > 1000, "{compared} natives were compared");
    assert!(present > 500, "only {present} of them were natives");
}

#[test]
fn a_rule_sees_the_same_fields_when_another_rule_asks_for_more() {
    let ws = Workspace::new(".");
    let project = Project::merge(fragments(&[spec("m0", &["x", "y"]), spec("m1", &["z"])]));
    let few = Reads {
        fields: ["name".to_owned(), "kind".to_owned()].into(),
        ..Reads::default()
    };
    let narrow = Local::new(&project, &ws, [few.clone()]);
    let wide = Local::new(&project, &ws, [everything()]);
    let mut seen = 0;

    for symbol in project.symbols() {
        let file = symbol.file.to_string_lossy();
        let narrow_key = attribute_key(SYMBOL, &class_of(&few), &file);
        let wide_key = attribute_key(SYMBOL, &class_of(&everything()), &file);
        let narrow = narrow
            .pull(NATIVE, &narrow_key)
            .unwrap()
            .downcast::<Natives>()
            .unwrap();
        let wide = wide
            .pull(NATIVE, &wide_key)
            .unwrap()
            .downcast::<Natives>()
            .unwrap();
        let id = symbol.id.as_str();
        let (Some(Data::Map(narrow)), Some(Data::Map(wide))) = (
            narrow.get(id).and_then(|built| built.native()),
            wide.get(id).and_then(|built| built.native()),
        ) else {
            panic!("{symbol:?} has no native");
        };
        for (field, value) in narrow {
            assert_eq!(wide.get(field), Some(value), "{field} of {:?}", symbol.id);
        }
        assert!(wide.len() > narrow.len());
        seen += 1;
    }

    assert!(seen > 0);
}

/// The digest the graph keeps of the nodes of a file holds what is read of
/// them, so a line added above a declaration moves it only for who reads where
/// the declaration is.
#[test]
fn a_line_added_above_leaves_the_nodes_no_place_is_read_of() {
    let ws = Workspace::new(".");
    let reads = Reads {
        fields: ["name".to_owned()].into(),
        ..Reads::default()
    };
    for kind in [SYMBOL, FUNCTION] {
        let made = |shift| {
            let part = Spec {
                shift,
                ..spec("m0", &["x"])
            };
            let project = Project::merge(fragments(&[part]));
            let local = Local::new(&project, &ws, [reads.clone()]);
            let key = attribute_key(kind, &class_of(&reads), "p0.rs");
            let natives = local.pull(NATIVE, &key).unwrap();
            digest(natives.downcast::<Natives>().unwrap().as_ref()).unwrap()
        };

        assert_eq!(made(0), made(3), "{kind:?}");
    }
}

#[test]
fn an_edit_measures_the_file_it_changed_and_no_other() {
    let mut specs = vec![spec("m0", &["x"]), spec("m1", &["y"])];
    let mut graph = Graph::in_memory(Options::default().data(runtime())).unwrap();
    let pull = |graph: &Graph| {
        (0..2)
            .map(|at| graph.query(&MEASURED, &specs_path(at)).unwrap())
            .collect::<Vec<_>>()
    };
    Host::set_units(&mut graph, &fragments(&specs)).unwrap();
    let before = pull(&graph);
    graph.take_executed();

    specs[1].shift = 3;
    Host::set_units(&mut graph, &fragments(&specs)).unwrap();
    let after = pull(&graph);
    let ran = graph.take_executed();

    assert_eq!(before[0], after[0]);
    assert!(ran.iter().any(|label| label.contains("p1.rs")), "{ran:?}");
    assert!(
        !ran.iter()
            .any(|label| label.contains("measures") && label.contains("p0.rs")),
        "{ran:?}"
    );
}

#[test]
fn the_attributes_of_a_comment_follow_the_text_of_its_file() {
    let mut graph = Graph::in_memory(Options::default()).unwrap();
    let mut part = Spec {
        shift: 2,
        ..spec("m0", &["x"])
    }
    .fragment("p0.rs");
    part.comments = vec![Comment {
        file: "p0.rs".into(),
        span: Span {
            start: Position { line: 1, col: 1 },
            end: Position { line: 1, col: 6 },
        },
        text: "// hi".to_owned(),
        attached_to: None,
    }];
    Host::set_units(&mut graph, &[part]).unwrap();
    let text = |graph: &mut Graph, text: &str| {
        let content = Some(Content::of_text(text));
        graph
            .set_input(&OVERLAY, &"p0.rs".to_owned(), content, Durability::Volatile)
            .unwrap();
    };
    let field = |graph: &Graph, name: &str| {
        let key = attribute_key(COMMENT, "", "p0.rs");
        let natives = Pull::new(graph).pull(NATIVE, &key).unwrap();
        let natives = natives.downcast::<Natives>().unwrap();
        let Some(Data::Map(map)) = natives.get("00000000").and_then(|built| built.native()) else {
            panic!("no native");
        };
        map[name].clone()
    };

    text(&mut graph, "// hi\nfn x() {}\n");
    assert_eq!(field(&graph, "standalone"), Data::Bool(true));
    assert_eq!(field(&graph, "gap"), Data::Int(0));

    text(&mut graph, "// hi\n\nfn x() {}\n");
    assert_eq!(field(&graph, "gap"), Data::Int(1));
}

#[test]
fn what_a_rule_releases_of_a_file_is_computed_again_comments_included() {
    let local =
        lighthouse_spec::Catalog::from_local(Default::default(), &lighthouse_test_support::cel())
            .unwrap();
    let comp = crate::compose(&lighthouse_test_support::libraries()).unwrap();
    let checks = crate::Checks::new(&comp, "local", &local).unwrap();
    let attribute_source = lighthouse_plugin::Plugin::attribute_source(&checks).unwrap();
    let specs = [spec("m0", &["x"])];
    let options = Options::default().data(runtime());
    let graph = primed(Graph::in_memory(options).unwrap(), &specs);
    let file = specs_path(0);
    let pulls = [(SYMBOL, class_of(&everything())), (COMMENT, String::new())];
    let pull_all = |graph: &Graph| {
        for (kind, class) in &pulls {
            let key = attribute_key(*kind, class, &file);
            Pull::new(graph).pull(NATIVE, &key).unwrap();
        }
    };
    pull_all(&graph);
    graph.take_executed();

    for (kind, _) in &pulls {
        attribute_source
            .release(&graph, (kind.name(), &everything()), &file)
            .unwrap();
    }
    pull_all(&graph);

    let again = graph.take_executed();
    let natives = again.iter().filter(|label| label.starts_with("native"));
    assert_eq!(natives.count(), 2, "{again:?}");
}

#[test]
fn a_body_edit_runs_the_attributes_of_the_files_it_reaches_and_of_no_other() {
    let mut specs: Vec<Spec> = (0..5)
        .map(|n| {
            let mut s = spec(&format!("m{n}"), &["x", "y"]);
            s.methods = vec!["x".to_owned(), "y".to_owned()];
            s
        })
        .collect();
    specs[0].calls.push(("x".to_owned(), "m1::y".to_owned()));
    let mut graph = Graph::in_memory(Options::default().data(runtime())).unwrap();
    let class = class_of(&everything());
    graph
        .set_input(&READS, &class, everything(), Durability::Stable)
        .unwrap();
    graph
        .set_input(
            &CONVENTIONS,
            &(),
            Conventions::default(),
            Durability::Stable,
        )
        .unwrap();
    let pull_all = |graph: &Graph| {
        let pull = Pull::new(graph);
        for at in 0..5 {
            for kind in [SYMBOL, FUNCTION, TEST] {
                let key = attribute_key(kind, &class, &specs_path(at));
                pull.pull(NATIVE, &key).unwrap();
            }
        }
    };
    Host::set_units(&mut graph, &fragments(&specs)).unwrap();
    pull_all(&graph);
    graph.take_executed();

    specs[1].bulk = 1;
    Host::set_units(&mut graph, &fragments(&specs)).unwrap();
    pull_all(&graph);
    let ran = graph.take_executed();

    let natives: Vec<&String> = ran
        .iter()
        .filter(|label| label.starts_with("native"))
        .collect();
    assert!(!natives.is_empty(), "{ran:?}");
    for label in natives {
        let reached = label.contains("p0.rs") || label.contains("p1.rs");
        assert!(reached, "{label}");
    }
    assert!(
        !ran.iter().any(|label| label.starts_with("symbols")),
        "{ran:?}"
    );
}

/// A graph with the inputs the attributes read, over the units of `specs`.
fn primed(mut graph: Graph, specs: &[Spec]) -> Graph {
    let class = class_of(&everything());
    graph
        .set_input(&READS, &class, everything(), Durability::Stable)
        .unwrap();
    graph
        .set_input(
            &CONVENTIONS,
            &(),
            Conventions::default(),
            Durability::Stable,
        )
        .unwrap();
    Host::set_units(&mut graph, &fragments(specs)).unwrap();
    graph
}

fn pull_fields(graph: &Graph, files: usize) {
    let pull = Pull::new(graph);
    for at in 0..files {
        for kind in [SYMBOL, FUNCTION, TEST] {
            let key = attribute_key(kind, &class_of(&everything()), &specs_path(at));
            pull.pull(NATIVE, &key).unwrap();
        }
    }
}

fn indexed(ran: &[String]) -> Vec<&String> {
    ran.iter()
        .filter(|label| label.starts_with("index") || label.starts_with("aggregate"))
        .collect()
}

#[test]
fn a_new_process_reads_the_indexes_from_the_store_and_runs_no_aggregate() {
    let specs: Vec<Spec> = (0..3)
        .map(|n| {
            let mut s = spec(&format!("m{n}"), &["x", "y"]);
            s.methods = vec!["x".to_owned(), "y".to_owned()];
            s
        })
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graph.db");
    let open = || {
        // Verify mode reruns one green node in a period, which this test would
        // count as an aggregate that ran.
        let options = Options {
            verify: 0,
            ..Options::default().data(runtime())
        };
        primed(Graph::open(&path, options).unwrap(), &specs)
    };
    let mut graph = open();
    pull_fields(&graph, 3);
    assert!(!indexed(&graph.take_executed()).is_empty());
    graph.commit().unwrap();
    drop(graph);

    let graph = open();
    pull_fields(&graph, 3);

    let ran = graph.take_executed();
    assert!(
        ran.iter().any(|label| label.starts_with("native")),
        "{ran:?}"
    );
    assert_eq!(indexed(&ran), Vec::<&String>::new());
}

#[test]
fn a_revert_of_a_comment_edit_runs_no_attribute_and_no_index() {
    let specs = vec![spec("m0", &["x"]), spec("m1", &["y"])];
    let mut graph = primed(
        // Verify mode reruns a green node in a period, which this test would
        // count as an attribute or an index that ran.
        Graph::in_memory(Options {
            verify: 0,
            ..Options::default().data(runtime())
        })
        .unwrap(),
        &specs,
    );
    let text = |graph: &mut Graph, text: &str| {
        let content = Some(Content::of_text(text));
        graph
            .set_input(&OVERLAY, &"p0.rs".to_owned(), content, Durability::Volatile)
            .unwrap();
    };
    text(&mut graph, "fn x() {}\n");
    pull_fields(&graph, 2);
    text(&mut graph, "// note\nfn x() {}\n");
    pull_fields(&graph, 2);
    graph.take_executed();

    text(&mut graph, "fn x() {}\n");
    pull_fields(&graph, 2);

    let ran = graph.take_executed();
    let made: Vec<&String> = ran
        .iter()
        .filter(|label| label.starts_with("native") || label.starts_with("index"))
        .collect();
    assert_eq!(made, Vec::<&String>::new());
}

fn specs_path(at: usize) -> String {
    format!("p{at}.rs")
}

#[test]
fn the_builder_emits_exactly_the_symbol_natives_of_the_table() {
    let ws = Workspace::new(".");
    let mut specs = vec![spec("m0", &["x", "y"]), spec("m1", &["z"])];
    specs[0].tested = true;
    specs[0].methods = vec!["x".to_owned(), "y".to_owned()];
    specs[0].calls.push(("x".to_owned(), "m1::z".to_owned()));
    let project = Project::merge(fragments(&specs));
    let local = Local::new(&project, &ws, [everything(), everything(), everything()]);
    let mut emitted = BTreeSet::new();
    for symbol in project.symbols() {
        let file = symbol.file.to_string_lossy();
        for kind in [SYMBOL, FUNCTION, TEST] {
            let key = attribute_key(kind, &class_of(&everything()), &file);
            let natives = local
                .pull(NATIVE, &key)
                .unwrap()
                .downcast::<Natives>()
                .unwrap();
            if let Some(Data::Map(map)) = natives.get(symbol.id.as_str()).and_then(|b| b.native()) {
                emitted.extend(map.keys().cloned());
            }
        }
    }
    let table: BTreeSet<String> = crate::native::host()
        .into_iter()
        .filter(|n| {
            use lighthouse_spec::SubjectKind as S;
            matches!(n.subject, S::Symbol | S::Function | S::Test)
        })
        .map(|n| n.field)
        .collect();
    let undeclared: Vec<_> = emitted.difference(&table).collect();
    let unobserved: Vec<_> = table.difference(&emitted).collect();
    assert!(
        undeclared.is_empty(),
        "the builder emits what the table lacks: {undeclared:?}"
    );
    assert!(
        unobserved.is_empty(),
        "the table has rows the builder does not emit: {unobserved:?}"
    );
}

#[test]
fn the_builder_emits_exactly_the_natives_of_the_table_for_a_module_an_edge_an_event_and_a_rule() {
    use lighthouse_model::{
        Document,
        ucm::{Event, EventKind},
    };
    use lighthouse_spec::SubjectKind as S;

    let ws = Workspace::new(".");
    let mut specs = vec![spec("m0", &["x", "y"]), spec("m1", &["z"])];
    specs[0].imports = vec!["m1".to_owned()];
    specs[0].calls.push(("x".to_owned(), "m1::z".to_owned()));
    let mut parts = fragments(&specs);
    parts[0].functions[0].events.push(Event {
        kind: EventKind::ErrorCompare,
        span: at(1),
        detail: None,
        operands: Vec::new(),
        asserts_error: None,
    });
    let project = Project::merge(parts);
    let indexes = crate::indexes::Computed::new(&project);
    let needs = crate::library::Needs::reading_fields(&everything());
    let over = crate::builder::Over {
        model: &project,
        indexes: &indexes,
        ws: &ws,
    };
    let builder = crate::builder::Builder::over(over, &needs, "rust");
    let keys = |value: serde_json::Value| -> BTreeSet<String> {
        value.as_object().unwrap().keys().cloned().collect()
    };
    let table = |subject: S| -> BTreeSet<String> {
        crate::native::host()
            .into_iter()
            .filter(|n| n.subject == subject)
            .map(|n| n.field)
            .collect()
    };

    let declared = crate::modules::index(&project);
    let (path, _) = declared.iter().next().unwrap();
    let module = project.module(path).unwrap();
    assert_eq!(
        keys(builder.module(module, &declared[module.path.as_str()])),
        table(S::Module)
    );
    let reference = project.all_references().next().unwrap();
    let file = std::path::Path::new("a.rs");
    assert_eq!(
        keys(builder.reference(reference, file, "id")),
        table(S::Reference)
    );
    let function = project
        .symbols()
        .find(|s| {
            project
                .function(&s.id)
                .is_some_and(|f| !f.events.is_empty())
        })
        .unwrap();
    let events = builder.event_fields(function);
    assert_eq!(
        keys(crate::eval::to_json(
            &cel::Value::try_from(events[0].native.as_ref()).unwrap()
        )),
        table(S::Event)
    );
    let document = Document {
        file: "r.yaml".into(),
        at: at(1).start,
        kind: "Rule".to_owned(),
        name: "p/a".to_owned(),
        uid: None,
        labels: Default::default(),
    };
    let known: serde_json::Value = crate::base::COMPUTED_RULE_ATTRIBUTES
        .iter()
        .map(|field| ((*field).to_owned(), serde_json::Value::Null))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert_eq!(
        keys(crate::base::document(&document, Some(&known))),
        table(S::Rule)
    );
}
