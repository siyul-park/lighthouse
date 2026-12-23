//! A run with the cache answers as a run without it when a file that a unit
//! looked for appears or goes, though no file of that unit moved.

use std::{
    fs,
    path::Path,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use lighthouse_engine::Engine;
use lighthouse_model::{
    Incomplete, Position, Span,
    ucm::{Fragment, Module, Node, Reference, ReferenceKind, Resolution, Target},
};
use lighthouse_plugin::{
    Error as PluginError, Fragments, Indexed, LanguageManifest, LanguageProvider, Plugin,
    PluginManifest, Registry, Unit, Workspace,
};
use lighthouse_spec::Config;
use serde_json::{Value, json};
use tempfile::TempDir;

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

fn typescript() -> Option<Vec<(&'static str, PathBuf)>> {
    lighthouse_test_support::lang_typescript().map(|dir| vec![("lang-typescript", dir)])
}

const PACKAGE: File = ("package.json", "{ \"name\": \"demo\" }\n");
const TSCONFIG: File = (
    "tsconfig.json",
    "{ \"compilerOptions\": { \"module\": \"preserve\" }, \"include\": [\"src\"] }\n",
);
const Q: File = ("src/q.ts", "export function q(): void {}\n");

#[test]
fn a_typescript_test_finds_the_subject_it_does_not_import() {
    let Some(plugins) = typescript() else { return };
    let test: File = ("src/foo.test.ts", "export const checked = 1;\n");
    let other: File = ("src/z.ts", "export const z = 1;\n");
    let subject: File = ("src/foo.ts", "export function foo(): void {}\n");

    follows(&plugins, &[PACKAGE, test, other], subject);
    follows(&plugins, &[PACKAGE, TSCONFIG, test, other], subject);
}

#[test]
fn a_typescript_import_is_resolved_again_when_its_file_appears_or_goes() {
    let Some(plugins) = typescript() else { return };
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
    let Some(plugins) = typescript() else { return };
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
    let Some(plugin) = lighthouse_test_support::lang_go() else {
        return;
    };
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
    let Some(python) = lighthouse_test_support::lang_python() else {
        return;
    };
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
    let Some(typescript) = lighthouse_test_support::lang_typescript() else {
        return;
    };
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

/// A language of `*.t` files, a unit each: a line `use <file>` imports the unit
/// of that file and refers to it. While `down`, it answers as the adapter does
/// for a process that fails: no unit, and why.
#[derive(Clone)]
struct Uses {
    manifest: PluginManifest,
    down: Arc<AtomicBool>,
}

impl Plugin for Uses {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        vec![Box::new(UsesLanguage(
            LanguageManifest::new("t", vec!["**/*.t".to_owned()]),
            Arc::clone(&self.down),
        ))]
    }
}

struct UsesLanguage(LanguageManifest, Arc<AtomicBool>);

impl LanguageProvider for UsesLanguage {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }

    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        if self.1.load(Ordering::SeqCst) {
            return Ok(Indexed {
                incomplete: vec![Incomplete {
                    path: None,
                    provider: None,
                    reason: "the provider is down".to_owned(),
                }],
                ..Indexed::default()
            });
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

#[test]
fn an_answer_a_failed_run_could_not_renew_is_not_in_its_model() {
    let run = |root: &Path, down: bool, cache: Option<&Path>| {
        let mut registry = Registry::default();
        registry
            .register(&Uses {
                manifest: PluginManifest {
                    id: "uses".to_owned(),
                    version: "0".to_owned(),
                },
                down: Arc::new(AtomicBool::new(down)),
            })
            .unwrap();
        let config = Config::parse_inline("plugins = [\"uses\"]\n").unwrap();
        let engine =
            Engine::new(registry, config, lighthouse_test_support::bundled(), root).unwrap();
        answered(engine, cache)
    };
    let importer: File = ("a.t", "use b.t\n");
    let changes: [(&str, Option<&str>); 2] = [("changes", Some("two\n")), ("goes", None)];

    for (change, text) in changes {
        let (project, cache) = project(&[importer, ("b.t", "one\n")]);
        let root = project.path();
        let before = run(root, false, Some(cache.path()));
        match text {
            Some(text) => write(root, ("b.t", text)),
            None => fs::remove_file(root.join("b.t")).unwrap(),
        }

        let warm = run(root, true, Some(cache.path()));
        let uncached = run(root, true, None);
        let later = run(root, false, Some(cache.path()));

        assert_ne!(before["references"], uncached["references"], "{change}");
        assert_eq!(warm, uncached, "the imported file {change}");
        assert_eq!(later, run(root, false, None), "once it answers, {change}");
    }
}
