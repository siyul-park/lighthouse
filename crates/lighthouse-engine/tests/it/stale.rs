//! A run with the cache answers as a run without it when a file that a unit
//! looked for appears or goes, though no file of that unit moved.

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    path::PathBuf,
    sync::{Arc, Mutex},
};

use lighthouse_engine::Engine;
use lighthouse_model::{
    Incomplete, Position, Span,
    ucm::{Fragment, Module, Node, Reference, ReferenceKind, Resolution, Target},
};
use lighthouse_plugin::{
    Error as PluginError, Fragments, Indexed, LanguageManifest, LanguageProvider, Unit, Workspace,
};
use lighthouse_spec::Config;
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::support::{Double, registry_of};

/// Every fence of a Markdown page is a region of the language it names.
const INJECTIONS: &str = "injections = [{ id = \"markdown-code\", files = [\"**/*.md\"], \
    select = \"$..?(@.kind == \\\"code_block\\\")\", languageFrom = \"$.lang\", \
    context = { example = true, info = { select = \"$.info\" } } }]\n";

/// A file that appears or goes: its path and its text.
type File = (&'static str, &'static str);

/// What a run says of the model that one file can change for another: the
/// modules and what each tests, the references and how each resolved, and
/// what the run could not do.
fn seen(plugins: &[(&str, PathBuf)], root: &Path, cache: Option<&Path>) -> Value {
    let listed: Vec<String> = plugins
        .iter()
        .map(|(id, path)| {
            format!(
                "{{ id = \"{id}\", path = {:?} }}",
                path.display().to_string()
            )
        })
        .collect();
    let config =
        Config::parse_inline(&format!("plugins = [{}]\n{INJECTIONS}", listed.join(", "))).unwrap();
    let registry = lighthouse_test_support::pooled(lighthouse_test_support::registry, &config)();
    let config = config.enabling(registry.manifests().iter().map(|m| m.id.as_str()));
    let engine = Engine::new(registry, config, lighthouse_test_support::bundled(), root).unwrap();
    answered(engine, cache)
}

/// What [`seen`] tells of the run of `engine`, with the cache at `cache`.
fn answered(engine: Engine, cache: Option<&Path>) -> Value {
    let engine = match cache {
        Some(dir) => engine.with_cache(dir.to_owned(), u64::MAX),
        None => engine,
    };
    let outcome = engine.check_project(&[], &[]).unwrap();
    let model = serde_json::to_value(&outcome.project).unwrap();
    let pick = |kind: &str, keys: &[&str]| -> Vec<Value> {
        model["inner"]["all"][kind]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| keys.iter().map(|key| item[*key].clone()).collect())
            .collect()
    };
    json!({
        "modules": pick("modules", &["path", "test_of"]),
        "references": pick("references", &["from", "to", "resolution"]),
        "notices": outcome.run.notices,
        "incomplete": outcome.run.incomplete,
    })
}

fn write(root: &Path, (path, text): File) {
    let target = root.join(path);
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    fs::write(target, text).unwrap();
}

fn project(files: &[File]) -> (TempDir, TempDir) {
    let project = tempfile::tempdir().unwrap();
    for file in files {
        write(project.path(), *file);
    }
    (project, tempfile::tempdir().unwrap())
}

/// Whether a warm run sees what an uncached one does, once after `file`
/// appears in the project and once, from another cache, after it goes.
fn follows(plugins: &[(&str, PathBuf)], files: &[File], file: File) {
    let mut stale = Vec::new();
    for appears in [true, false] {
        let mut start = files.to_vec();
        if !appears {
            start.push(file);
        }
        let (project, cache) = project(&start);
        let root = project.path();
        let before = seen(plugins, root, Some(cache.path()));
        if appears {
            write(root, file);
        } else {
            fs::remove_file(root.join(file.0)).unwrap();
        }
        let warm = seen(plugins, root, Some(cache.path()));
        let uncached = seen(plugins, root, None);
        let change = if appears { "appears" } else { "goes" };
        assert_ne!(before, uncached, "{} {change}: nothing to see", file.0);
        if warm != uncached {
            stale.push(format!(
                "{} {change}\n  warm: {warm}\n  uncached: {uncached}",
                file.0
            ));
        }
    }
    assert!(stale.is_empty(), "{}", stale.join("\n"));
}

fn typescript() -> Vec<(&'static str, PathBuf)> {
    vec![(
        "lang-typescript",
        lighthouse_test_support::lang_typescript(),
    )]
}

const PACKAGE: File = ("package.json", "{ \"name\": \"demo\" }\n");
const TSCONFIG: File = (
    "tsconfig.json",
    "{ \"compilerOptions\": { \"module\": \"preserve\" }, \"include\": [\"src\"] }\n",
);
const Q: File = ("src/q.ts", "export function q(): void {}\n");

#[test]
fn a_typescript_test_finds_the_subject_it_does_not_import() {
    let plugins = typescript();
    let test: File = ("src/foo.test.ts", "export const checked = 1;\n");
    let other: File = ("src/z.ts", "export const z = 1;\n");
    let subject: File = ("src/foo.ts", "export function foo(): void {}\n");

    follows(&plugins, &[PACKAGE, test, other], subject);
    follows(&plugins, &[PACKAGE, TSCONFIG, test, other], subject);
}

#[test]
fn a_typescript_import_is_resolved_again_when_its_file_appears_or_goes() {
    let plugins = typescript();
    let importer: File = ("src/a.ts", "import { q } from \"./q\";\n\nq();\n");
    let by_js: File = ("src/b.ts", "import { q } from \"./q.js\";\n\nq();\n");
    let index: File = ("src/c.ts", "import { r } from \"./sub/deeper\";\n\nr();\n");
    let below: File = ("src/sub/deeper/index.ts", "export function r(): void {}\n");

    follows(&plugins, &[PACKAGE, importer], Q);
    follows(&plugins, &[PACKAGE, TSCONFIG, importer], Q);
    follows(&plugins, &[PACKAGE, by_js], Q);
    follows(&plugins, &[PACKAGE, index], below);
}

#[test]
fn a_typescript_import_is_resolved_again_wherever_its_resolution_looks() {
    let plugins = typescript();
    let mapped: File = (
        "tsconfig.json",
        "{ \"compilerOptions\": { \"module\": \"preserve\", \"paths\": { \"@x/*\": [\"./src/x/*\"] } }, \"include\": [\"src\"] }\n",
    );
    let based: File = (
        "tsconfig.json",
        "{ \"compilerOptions\": { \"module\": \"preserve\", \"baseUrl\": \".\", \"ignoreDeprecations\": \"6.0\" }, \"include\": [\"src\"] }\n",
    );
    let by_path: File = ("src/a.ts", "import { q } from \"@x/q\";\n\nq();\n");
    let by_base: File = ("src/a.ts", "import { q } from \"src/q\";\n\nq();\n");
    let by_name: File = ("src/a.ts", "import { q } from \"./q\";\n\nq();\n");
    let in_x: File = ("src/x/q.ts", Q.1);
    let index: File = ("src/q/index.ts", Q.1);
    let manifest: File = ("src/q/package.json", "{ \"main\": \"custom.js\" }\n");
    let custom: File = ("src/q/custom.ts", Q.1);

    follows(&plugins, &[PACKAGE, mapped, by_path], in_x);
    follows(&plugins, &[PACKAGE, based, by_base], Q);
    follows(&plugins, &[PACKAGE, by_name, index], Q);
    follows(&plugins, &[PACKAGE, TSCONFIG, by_name, index], Q);
    follows(&plugins, &[PACKAGE, by_name, manifest], custom);
}

#[test]
fn a_go_import_is_resolved_again_when_its_package_appears_or_goes() {
    let plugin = lighthouse_test_support::lang_go();
    let module: File = ("go.mod", "module example.com/m\n\ngo 1.22\n");
    let importer: File = (
        "a/a.go",
        "package a\n\nimport \"example.com/m/b\"\n\nfunc A() { b.B() }\n",
    );
    let between: File = (
        "c/c.go",
        "package c\n\nimport \"example.com/m/a\"\n\nfunc C() { a.A() }\n",
    );
    let package: File = ("b/b.go", "package b\n\nfunc B() {}\n");

    follows(
        &[("lang-go", plugin)],
        &[module, importer, between],
        package,
    );
}

/// [`follows`] for a project with a page, checked by the provider `plugin`
/// beside the Markdown one.
fn hosting(plugin: (&'static str, PathBuf), files: &[File], file: File) {
    let markdown = ("lang-markdown", lighthouse_test_support::lang_markdown());
    follows(&[markdown, plugin], files, file);
}

#[test]
fn a_rust_region_is_read_again_when_the_code_it_uses_appears_or_goes() {
    let manifest: File = (
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    let lib: File = ("src/lib.rs", "pub mod later;\n");
    let page: File = (
        "README.md",
        "```rust\nuse demo::later::greet;\ngreet();\n```\n",
    );

    hosting(
        ("lang-rust", lighthouse_test_support::lang_rust()),
        &[manifest, lib, page],
        ("src/later.rs", "pub fn greet() {}\n"),
    );
}

#[test]
fn a_python_region_is_read_again_when_the_code_it_uses_appears_or_goes() {
    let python = lighthouse_test_support::lang_python();
    let page: File = (
        "README.md",
        "```python\nfrom later import greet\ngreet()\n```\n",
    );

    hosting(
        ("lang-python", python),
        &[("app.py", "x = 1\n"), page],
        ("later.py", "def greet():\n    pass\n"),
    );
}

#[test]
fn a_typescript_region_is_read_again_when_the_code_it_uses_appears_or_goes() {
    let typescript = lighthouse_test_support::lang_typescript();
    let page: File = (
        "README.md",
        "```ts\nimport { q } from \"../../src/q\";\n\nq();\n```\n",
    );

    hosting(
        ("lang-typescript", typescript),
        &[PACKAGE, ("src/a.ts", "export const a = 1;\n"), page],
        Q,
    );
}

/// How a provider that is down answers.
#[derive(Clone, Copy)]
enum Down {
    /// As the adapter does for a process that fails: the run is incomplete.
    Incomplete,
    /// As a provider in process does: with an error.
    Failed,
}

/// A language of `*.t` files, a unit each: a line `use <file>` imports the unit
/// of that file and refers to it. While `down`, it gives no unit, as a process
/// that fails does. `asked` keeps the units it was asked for.
struct UsesLanguage(LanguageManifest, Option<Down>, Arc<Mutex<Vec<String>>>);

impl LanguageProvider for UsesLanguage {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }

    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        self.2
            .lock()
            .unwrap()
            .extend(units.iter().map(|unit| unit.id.to_owned()));
        match self.1 {
            Some(Down::Incomplete) => {
                return Ok(Indexed {
                    incomplete: vec![Incomplete::new(None, "the provider is down")],
                    ..Indexed::default()
                });
            }
            Some(Down::Failed) => {
                return Err(PluginError::Failed("the provider is down".to_owned()));
            }
            None => {}
        }
        let units = units
            .iter()
            .map(|unit| {
                let source = &unit.files[0];
                let used: Vec<String> = source
                    .text
                    .lines()
                    .filter_map(|line| line.strip_prefix("use ").map(str::to_owned))
                    .collect();
                let start = Position { line: 1, col: 1 };
                let references = used
                    .iter()
                    .map(|to| Reference {
                        kind: ReferenceKind::Import,
                        from: Node::Module(unit.id.to_owned()),
                        to: Target::Path(to.clone()),
                        resolution: Resolution::Syntactic,
                        span: Span { start, end: start },
                        when: Default::default(),
                        external: false,
                        arguments: Vec::new(),
                    })
                    .collect();
                let fragment = Fragment {
                    files: vec![source.file.clone()],
                    modules: vec![Module {
                        path: unit.id.to_owned(),
                        name: None,
                        test_of: None,
                        language: None,
                        example: false,
                    }],
                    references,
                    ..Fragment::default()
                };
                let mut answer = Fragments::new(unit.id, vec![fragment]);
                answer.api = source.text.to_owned();
                answer.imports = used;
                answer
            })
            .collect();
        Ok(Indexed {
            units,
            ..Indexed::default()
        })
    }
}

/// Runs the [`UsesLanguage`] provider over `root`, and gives what the run sees
/// and the units it asked for.
fn used(root: &Path, down: Option<Down>, cache: Option<&Path>) -> (Value, Vec<String>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let language = UsesLanguage(
        LanguageManifest::new("t", vec!["**/*.t".to_owned()]),
        down,
        Arc::clone(&asked),
    );
    let uses = Double::new("uses", Vec::new(), Vec::new()).with_languages(vec![Box::new(language)]);
    let registry = registry_of(&[uses]);
    let config = Config::parse_inline("plugins = [\"uses\"]\n").unwrap();
    let engine = Engine::new(registry, config, lighthouse_test_support::bundled(), root).unwrap();
    let seen = answered(engine, cache);
    let asked = asked.lock().unwrap().clone();
    (seen, asked)
}

#[test]
fn an_answer_a_failed_run_could_not_renew_is_not_in_its_model() {
    let importer: File = ("a.t", "use b.t\n");
    let changes: [(&str, Option<&str>); 2] = [("changes", Some("two\n")), ("goes", None)];

    for down in [Down::Incomplete, Down::Failed] {
        for (change, text) in changes {
            let (project, cache) = project(&[importer, ("b.t", "one\n")]);
            let root = project.path();
            let (before, _) = used(root, None, Some(cache.path()));
            match text {
                Some(text) => write(root, ("b.t", text)),
                None => fs::remove_file(root.join("b.t")).unwrap(),
            }

            let (warm, _) = used(root, Some(down), Some(cache.path()));
            let (uncached, _) = used(root, Some(down), None);
            let (later, _) = used(root, None, Some(cache.path()));

            assert_ne!(before["references"], uncached["references"], "{change}");
            assert_eq!(warm["references"], uncached["references"], "{change}");
            assert_eq!(warm["modules"], uncached["modules"], "{change}");
            assert_ne!(warm["incomplete"], json!([]), "{change}");
            assert_eq!(later, used(root, None, None).0, "once it answers, {change}");
        }
    }
}

#[test]
fn an_answer_a_failed_run_left_out_serves_a_later_run() {
    let (project, cache) = project(&[("a.t", "use b.t\n"), ("b.t", "one\n")]);
    let root = project.path();
    let (before, _) = used(root, None, Some(cache.path()));
    write(root, ("b.t", "two\n"));
    used(root, Some(Down::Incomplete), Some(cache.path()));
    write(root, ("b.t", "one\n"));

    let (later, asked) = used(root, None, Some(cache.path()));

    assert_eq!(later, before);
    assert_eq!(asked, Vec::<String>::new());
}

/// A language whose answers never agree with what they import: each also
/// answers a unit nobody asked for, whose `api` the graph never holds, so the
/// unit that imports it is stale again after every round.
struct Restless(LanguageManifest);

impl LanguageProvider for Restless {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }

    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        let asked = units.iter().map(|unit| {
            let fragment = Fragment {
                files: vec![unit.files[0].file.clone()],
                ..Fragment::default()
            };
            let mut answer = Fragments::new(unit.id, vec![fragment]);
            answer.imports = vec!["ghost".to_owned()];
            answer
        });
        let mut ghost = Fragments::new("ghost", Vec::new());
        ghost.api = "never held".to_owned();
        Ok(Indexed {
            units: asked.chain([ghost]).collect(),
            ..Indexed::default()
        })
    }
}

#[test]
fn a_run_that_does_not_settle_is_incomplete() {
    let names = ["a.t", "b.t", "c.t", "d.t", "e.t", "f.t", "g.t"];
    let (project, _cache) = project(&names.map(|name| (name, "")));
    let language = Restless(LanguageManifest::new("t", vec!["**/*.t".to_owned()]));
    let plugin =
        Double::new("uses", Vec::new(), Vec::new()).with_languages(vec![Box::new(language)]);
    let config = Config::parse_inline("plugins = [\"uses\"]\n").unwrap();
    let engine = Engine::new(
        registry_of(&[plugin]),
        config,
        lighthouse_test_support::bundled(),
        project.path(),
    )
    .unwrap();

    let incomplete = answered(engine, None)["incomplete"].clone();

    assert_eq!(
        incomplete,
        json!([{
            "provider": "t",
            "reason": "7 unit(s) were still stale after 15 rounds of indexing, \
                their analysis may be out of date: a.t, b.t, c.t, d.t, e.t and 2 more",
        }])
    );
}

/// A language of two `*.t` files that import each other and whose `api` turns
/// over each time the unit is asked for, so that with a cache every state soon
/// has an earlier answer, and a round takes one back instead of asking.
struct Flipping(LanguageManifest, Arc<Mutex<BTreeMap<String, bool>>>);

impl LanguageProvider for Flipping {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }

    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        let mut turns = self.1.lock().unwrap();
        let units = units.iter().map(|unit| {
            let turn = turns.entry(unit.id.to_owned()).or_default();
            *turn = !*turn;
            let fragment = Fragment {
                files: vec![unit.files[0].file.clone()],
                ..Fragment::default()
            };
            let mut answer = Fragments::new(unit.id, vec![fragment]);
            answer.api = turn.to_string();
            answer.imports = vec![if unit.id == "a.t" { "b.t" } else { "a.t" }.to_owned()];
            answer
        });
        Ok(Indexed {
            units: units.collect(),
            ..Indexed::default()
        })
    }
}

#[test]
fn a_run_still_taking_answers_back_at_the_limit_is_incomplete() {
    let (project, cache) = project(&[("a.t", "one\n"), ("b.t", "one\n")]);
    let turns = Arc::new(Mutex::new(BTreeMap::new()));
    let run = || {
        let manifest = LanguageManifest::new("t", vec!["**/*.t".to_owned()]);
        let language = Flipping(manifest, Arc::clone(&turns));
        let plugin =
            Double::new("uses", Vec::new(), Vec::new()).with_languages(vec![Box::new(language)]);
        let config = Config::parse_inline("plugins = [\"uses\"]\n").unwrap();
        let engine = Engine::new(
            registry_of(&[plugin]),
            config,
            lighthouse_test_support::bundled(),
            project.path(),
        )
        .unwrap();
        answered(engine, Some(cache.path()))["incomplete"].clone()
    };
    run();
    write(project.path(), ("a.t", "two\n"));

    let incomplete = run();

    assert_eq!(incomplete.as_array().map_or(0, Vec::len), 1, "{incomplete}");
    assert!(
        incomplete[0]["reason"]
            .as_str()
            .is_some_and(|reason| reason.contains("still stale after 5 rounds")),
        "{incomplete}"
    );
}
