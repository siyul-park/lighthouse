#[path = "builders.rs"]
mod builders;

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use lighthouse_engine::{Engine, Error};
use lighthouse_model::{
    Diagnostic, Fingerprint, Incomplete, Options, Position, Severity, Span,
    ucm::{Capability, Fragment},
};
use lighthouse_model::{RunScope, TestScope, ucm::Applicability};
use lighthouse_plugin::{
    Analyzer, AnalyzerContext, AnalyzerManifest, Context, Conventions, Error as PluginError,
    Fragments, Indexed, LanguageManifest, LanguageProvider, Plugin, PluginManifest, Registry, Rule,
    RuleManifest, Source, Unit, Workspace,
};
use lighthouse_spec::Catalog;
use lighthouse_spec::Config;
use serde_json::{Value, json};
use tempfile::TempDir;

/// Records the size of every batch it is asked to index.
type Batches = Arc<Mutex<Vec<usize>>>;

struct Any {
    manifest: LanguageManifest,
    /// Files with this suffix are reported incomplete.
    fail_on: &'static str,
    /// A batch containing a file with this suffix fails as a whole.
    crash_on: &'static str,
    batches: Batches,
}

impl LanguageProvider for Any {
    fn manifest(&self) -> &LanguageManifest {
        &self.manifest
    }
    fn index(&self, ws: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        let files: Vec<&Source> = units.iter().flat_map(|unit| unit.files).collect();
        self.batches.lock().unwrap().push(files.len());
        let ends = |s: &Source, suffix: &str| s.file.path.to_string_lossy().ends_with(suffix);
        if files.iter().any(|s| ends(s, self.crash_on)) {
            return Err(PluginError::Failed("plugin crashed".to_owned()));
        }
        let mut indexed = Indexed::default();
        for unit in units {
            let mut answer = Fragments::new(unit.id, Vec::new());
            for source in unit.files {
                if ends(source, self.fail_on) {
                    answer.incomplete.push(Incomplete {
                        path: Some(source.file.path.clone()),
                        provider: None,
                        reason: "cannot index".to_owned(),
                    });
                    continue;
                }
                answer.fragments.push(Fragment {
                    files: vec![source.file.clone()],
                    ..Fragment::default()
                });
            }
            indexed.units.push(answer);
        }
        if !ws.tests.is_empty() {
            indexed.notices.push(format!("test files: {:?}", ws.tests));
        }
        Ok(indexed)
    }
}

/// Counts files in the merged project; project scope.
struct CountFiles(AnalyzerManifest);

impl Analyzer for CountFiles {
    fn manifest(&self) -> &AnalyzerManifest {
        &self.0
    }
    fn run(&self, ctx: &AnalyzerContext) -> Result<Value, PluginError> {
        Ok(json!(ctx.model.files().count()))
    }
}

struct Fake {
    meta: RuleManifest,
}

fn meta(
    id: &str,
    scope: RunScope,
    analyzers: &[&str],
    capabilities: &[Capability],
) -> RuleManifest {
    RuleManifest {
        id: id.to_owned(),
        uid: None,
        severity: Severity::Warn,
        scope,
        description: String::new(),
        docs: String::new(),
        analyzers: analyzers.iter().map(|a| (*a).to_owned()).collect(),
        capabilities: capabilities.to_vec(),
        applicability: Applicability::default(),
        revision: None,
        tools: Vec::new(),
    }
}

impl Rule for Fake {
    fn manifest(&self) -> &RuleManifest {
        &self.meta
    }
    fn validate(&self, options: &Options) -> Result<(), PluginError> {
        match options.keys().next() {
            Some(k) if k != "ok" => Err(PluginError::Options {
                rule: self.meta.id.clone(),
                message: k.clone(),
            }),
            _ => Ok(()),
        }
    }
    fn check(&self, ctx: &Context, _: &Options) -> Result<Vec<Diagnostic>, PluginError> {
        let at = Span {
            start: Position { line: 1, col: 1 },
            end: Position { line: 1, col: 1 },
        };
        let (file, message) = match ctx.file {
            Some((file, _)) => (file.path.clone(), "file".to_owned()),
            None => {
                let count: usize = ctx.analysis("fake/count-files")?;
                (
                    ctx.model.files().next().unwrap().path.clone(),
                    format!("{count} files"),
                )
            }
        };
        let fp = Fingerprint::new(&self.meta.id, &file.to_string_lossy(), "");
        let d = Diagnostic::new(&self.meta.id, Severity::Info, message, file, at, fp);
        Ok(vec![d.clone(), d])
    }
}

struct FakePlugin {
    manifest: PluginManifest,
    language: LanguageManifest,
    fail_on: &'static str,
    crash_on: &'static str,
    batches: Batches,
}

impl Plugin for FakePlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        vec![Box::new(Any {
            manifest: self.language.clone(),
            fail_on: self.fail_on,
            crash_on: self.crash_on,
            batches: Arc::clone(&self.batches),
        })]
    }
    fn analyzers(&self) -> Vec<Box<dyn Analyzer>> {
        vec![Box::new(CountFiles(AnalyzerManifest {
            id: "fake/count-files".to_owned(),
            requires: Vec::new(),
            scope: RunScope::Project,
        }))]
    }
    fn rules(&self) -> Vec<Box<dyn Rule>> {
        vec![
            Box::new(Fake {
                meta: meta("fake/each", RunScope::File, &[], &[]),
            }),
            Box::new(Fake {
                meta: meta("fake/all", RunScope::Project, &["fake/count-files"], &[]),
            }),
            Box::new(Fake {
                meta: RuleManifest {
                    applicability: Applicability {
                        tests: TestScope::Only,
                        ..Applicability::default()
                    },
                    ..meta("fake/tests", RunScope::File, &[], &[])
                },
            }),
            Box::new(Fake {
                meta: meta(
                    "fake/semantic",
                    RunScope::File,
                    &[],
                    &[Capability::SemanticReferences],
                ),
            }),
            Box::new(Fake {
                meta: meta("fake/calls", RunScope::File, &[], &[Capability::Calls]),
            }),
        ]
    }
}

fn registry(fail_on: &'static str) -> Registry {
    batched(fail_on, "!").0
}

fn batched(fail_on: &'static str, crash_on: &'static str) -> (Registry, Batches) {
    batched_as(any_language(), fail_on, crash_on)
}

/// The one language of the fake plugin: every file, tests under `tests/`.
fn any_language() -> LanguageManifest {
    LanguageManifest {
        conventions: Conventions {
            test_globs: vec!["tests/**".to_owned()],
            ..Conventions::default()
        },
        ..LanguageManifest::new("any", vec!["**".to_owned()])
    }
}

fn batched_as(
    language: LanguageManifest,
    fail_on: &'static str,
    crash_on: &'static str,
) -> (Registry, Batches) {
    let batches = Batches::default();
    let mut registry = Registry::default();
    registry
        .register(&FakePlugin {
            manifest: plugin_manifest("fake"),
            language,
            fail_on,
            crash_on,
            batches: Arc::clone(&batches),
        })
        .unwrap();
    (registry, batches)
}

fn plugin_manifest(id: &str) -> PluginManifest {
    PluginManifest {
        id: id.to_owned(),
        version: "0".to_owned(),
    }
}

/// A fallback provider, as a plain-text plugin would be.
struct Fallback(LanguageManifest);

impl Fallback {
    fn new() -> Self {
        Self(LanguageManifest {
            fallback: true,
            ..LanguageManifest::new("bin", vec!["**".to_owned()])
        })
    }
}

impl LanguageProvider for Fallback {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }
    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        Ok(Indexed {
            units: units
                .iter()
                .map(|unit| {
                    Fragments::new(
                        unit.id,
                        unit.files
                            .iter()
                            .map(|s| Fragment {
                                files: vec![s.file.clone()],
                                ..Fragment::default()
                            })
                            .collect(),
                    )
                })
                .collect(),
            ..Indexed::default()
        })
    }
}

struct FallbackPlugin(PluginManifest);

impl Plugin for FallbackPlugin {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        vec![Box::new(Fallback::new())]
    }
}

pub(crate) fn project(files: &[(&str, &[u8])]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        let path = dir.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    dir
}

pub(crate) fn engine(dir: &TempDir, toml: &str) -> Result<Engine, Error> {
    Engine::new(
        registry("!"),
        Config::parse_inline(toml).unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
}

pub(crate) const ALL: &str = r#"plugins = ["fake"]
[rules]
"fake/each" = "error"
"fake/all" = "warn"
"fake/semantic" = "warn"
"#;

fn root(dir: &TempDir) -> Vec<PathBuf> {
    vec![dir.path().to_owned()]
}

#[test]
fn project_scope_analyzer_sees_every_file_even_when_reporting_a_subset() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2"), ("b/z.txt", b"3")]);
    let engine = engine(&dir, ALL).unwrap();
    let out = engine
        .check(&[dir.path().join("b")], &["fake/all".to_owned()])
        .unwrap();
    // a/x.txt sorts first, so the project diagnostic lands outside `b` and is filtered.
    assert!(out.diagnostics.is_empty());
    let out = engine
        .check(&[dir.path().join("a")], &["fake/all".to_owned()])
        .unwrap();
    assert!(
        out.diagnostics.iter().all(|d| d.message == "3 files"),
        "{:?}",
        out.diagnostics
    );
    assert_eq!(out.diagnostics.len(), 2);
}

#[test]
fn outcome() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2")]);
    let engine = engine(
        &dir,
        "plugins = [\"fake\"]\n[rules]\n\"fake/each\" = \"error\"\n",
    )
    .unwrap();
    let out = engine.check(&[dir.path().join("b")], &[]).unwrap();
    let files: Vec<_> = out
        .diagnostics
        .iter()
        .map(|d| d.file.to_str().unwrap())
        .collect();
    assert_eq!(files, ["b/y.txt", "b/y.txt"]);
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.severity == Severity::Error)
    );
}

#[test]
fn outcome_file() {
    let dir = project(&[("a/x.txt", b"1")]);
    let engine = engine(&dir, "plugins = [\"fake\"]\n").unwrap();

    let out = engine.check_project(&[], &[]).unwrap();

    assert_eq!(
        out.file(Path::new("a/x.txt")).map(|f| f.path.as_path()),
        Some(Path::new("a/x.txt"))
    );
    assert!(out.file(Path::new("a/none.txt")).is_none());
}

#[test]
fn identical_findings_get_distinct_fingerprints() {
    let dir = project(&[("x.txt", b"1")]);
    let engine = engine(
        &dir,
        "plugins = [\"fake\"]\n[rules]\n\"fake/each\" = \"warn\"\n",
    )
    .unwrap();
    let out = engine.check(&root(&dir), &[]).unwrap();
    assert_eq!(out.diagnostics.len(), 2);
    assert_ne!(
        out.diagnostics[0].fingerprint,
        out.diagnostics[1].fingerprint
    );
}

#[test]
fn missing_capability_skips_with_notice() {
    let dir = project(&[("x.txt", b"1")]);
    let out = engine(&dir, ALL)
        .unwrap()
        .check(&root(&dir), &["fake/semantic".to_owned()])
        .unwrap();
    assert!(out.diagnostics.is_empty());
    assert!(
        out.notices
            .iter()
            .any(|n| n.contains("fake/semantic") && n.contains("semantic-references"))
    );
}

/// A rule about calls to code outside the project is not applicable to a
/// language that does not state them: it is skipped with a notice, never clean.
#[test]
fn a_rule_about_calls_is_not_applicable_to_a_language_that_does_not_state_them() {
    let dir = project(&[("x.txt", b"1")]);
    let out = engine(
        &dir,
        "plugins = [\"fake\"]\n[rules]\n\"fake/calls\" = \"warn\"\n",
    )
    .unwrap()
    .check(&root(&dir), &["fake/calls".to_owned()])
    .unwrap();
    assert!(out.diagnostics.is_empty());
    assert!(
        out.notices
            .iter()
            .any(|n| n.starts_with("fake/calls: skipped") && n.contains("calls")),
        "{:?}",
        out.notices
    );
}

/// What the run skips for a missing capability is what `gate` refuses, for
/// every rule of the plugin, and the notice names the capability `gate` names.
#[test]
fn the_run_skips_exactly_the_rules_the_gate_refuses() {
    let dir = project(&[("x.txt", b"1")]);
    let engine = engine(&dir, ALL).unwrap();
    let rules = registry("!");
    let mut refused = 0;
    for id in ["fake/each", "fake/all", "fake/semantic"] {
        let rule = rules.rule(id).unwrap();
        let gate = engine.gate(rule, "any");
        let out = engine.check(&root(&dir), &[id.to_owned()]).unwrap();
        let skipped = out
            .notices
            .iter()
            .find(|n| n.starts_with(&format!("{id}: skipped")));

        assert_eq!(gate.is_err(), skipped.is_some(), "{id}: {:?}", out.notices);
        if let Err(unmet) = gate {
            refused += 1;
            let named = unmet[0].requirement.capability().unwrap();
            assert!(skipped.unwrap().contains(&named.to_string()), "{id}");
        }
    }
    assert_eq!(
        refused, 1,
        "the semantic rule is the one the provider lacks"
    );
}

#[test]
fn unreadable_and_unindexed_files_are_incomplete_not_notices() {
    let dir = project(&[
        ("ok.txt", b"1"),
        ("bin.dat", &[0xff, 0xfe]),
        ("bad.skip", b"x"),
    ]);
    let engine = Engine::new(
        registry(".skip"),
        Config::parse_inline(ALL).unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let out = engine
        .check(&root(&dir), &["fake/each".to_owned()])
        .unwrap();
    let parts: Vec<_> = out
        .incomplete
        .iter()
        .map(|i| {
            (
                i.path.as_deref().and_then(|p| p.to_str()),
                i.reason.as_str(),
            )
        })
        .collect();
    assert_eq!(
        parts,
        [
            (Some("bad.skip"), "cannot index"),
            (Some("bin.dat"), "not valid UTF-8"),
        ]
    );
    assert!(out.notices.is_empty(), "{:?}", out.notices);
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.file.to_str() == Some("ok.txt"))
    );
}

#[test]
fn non_utf8_data_claimed_only_by_a_fallback_provider_is_a_notice() {
    let dir = project(&[("ok.txt", b"1"), ("image.png", &[0xff, 0xfe])]);
    let mut registry = Registry::default();
    registry
        .register(&FallbackPlugin(plugin_manifest("bin")))
        .unwrap();
    let engine = Engine::new(
        registry,
        Config::parse_inline("plugins = [\"bin\"]").unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let out = engine.check(&root(&dir), &[]).unwrap();
    assert!(out.incomplete.is_empty());
    assert!(out.notices.contains("image.png: skipped, not valid UTF-8"));
}

#[test]
fn a_provider_with_an_execution_error_makes_its_whole_batch_incomplete_in_one_entry() {
    let dir = project(&[("a.txt", b"1"), ("b.txt", b"2"), ("boom.crash", b"3")]);
    let (registry, batches) = batched("!", ".crash");
    let engine = Engine::new(
        registry,
        Config::parse_inline(ALL).unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let out = engine
        .check(&root(&dir), &["fake/each".to_owned()])
        .unwrap();
    assert!(out.diagnostics.is_empty());
    assert_eq!(out.incomplete.len(), 1);
    let part = &out.incomplete[0];
    assert_eq!(part.path, None);
    assert!(
        part.reason
            .contains("language `any` had an execution error"),
        "{}",
        part.reason
    );
    assert!(part.reason.contains("3 file(s)") && part.reason.contains("plugin crashed"));
    assert_eq!(*batches.lock().unwrap(), [3]);
}

#[test]
fn a_provider_is_told_which_of_its_files_are_test_files() {
    let dir = project(&[("a.txt", b"1"), ("tests/b.txt", b"2")]);

    let out = engine(&dir, ALL).unwrap().check(&root(&dir), &[]).unwrap();

    assert!(
        out.notices.contains(r#"test files: {"tests/b.txt"}"#),
        "{:?}",
        out.notices
    );
}

#[test]
fn each_provider_is_called_once_with_all_its_files() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2"), ("z.txt", b"3")]);
    let (registry, batches) = batched("!", "!");
    let engine = Engine::new(
        registry,
        Config::parse_inline(ALL).unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    engine.check(&root(&dir), &[]).unwrap();
    engine.check(&[dir.path().join("a")], &[]).unwrap();
    assert_eq!(
        *batches.lock().unwrap(),
        [3],
        "the second run finds every unit current and asks none"
    );
}

#[test]
fn paths_outside_the_root_are_incomplete() {
    let dir = project(&[("x.txt", b"1")]);
    let outside = project(&[("y.txt", b"1")]);
    let out = engine(&dir, ALL)
        .unwrap()
        .check(&[outside.path().to_owned()], &["fake/each".to_owned()])
        .unwrap();
    assert!(out.diagnostics.is_empty());
    assert!(out.notices.is_empty());
    assert_eq!(out.incomplete.len(), 1);
    assert!(out.incomplete[0].reason.contains("outside"));
    assert_eq!(out.incomplete[0].path.as_deref(), Some(outside.path()));
}

#[test]
fn only_must_name_an_enabled_rule() {
    let dir = project(&[("x.txt", b"1")]);
    let engine = engine(
        &dir,
        "plugins = [\"fake\"]\n[rules]\n\"fake/each\" = \"warn\"\n",
    )
    .unwrap();
    assert!(matches!(
        engine.check(&root(&dir), &["fake/all".to_owned()]),
        Err(Error::RuleNotEnabled(_))
    ));
    assert!(matches!(
        engine.check(&root(&dir), &["fake/nope".to_owned()]),
        Err(Error::UnknownRule(_))
    ));
}

#[test]
fn outcome_exit_code() {
    let dir = project(&[("x.txt", b"1"), ("bad.skip", b"x")]);
    let code = |level: &str, fail_on: lighthouse_engine::FailOn| {
        let toml = format!("plugins = [\"fake\"]\n[rules]\n\"fake/each\" = \"{level}\"\n");
        engine(&dir, &toml)
            .unwrap()
            .check(&root(&dir), &[])
            .unwrap()
            .exit_code(fail_on, false)
    };
    let lenient = lighthouse_engine::FailOn::default();
    let strict = lighthouse_engine::FailOn::from(true);
    let at_most = |n| lighthouse_engine::FailOn {
        strict: false,
        max_warnings: Some(n),
    };
    assert_eq!(code("error", lenient), 1);
    assert_eq!(code("warn", lenient), 0);
    assert_eq!(code("warn", strict), 1);
    assert_eq!(code("info", strict), 0);
    assert_eq!(code("off", strict), 0);
    // Warnings are tolerated up to the number given, and fail past it.
    let warnings = engine(
        &dir,
        "plugins = [\"fake\"]\n[rules]\n\"fake/each\" = \"warn\"\n",
    )
    .unwrap()
    .check(&root(&dir), &[])
    .unwrap()
    .diagnostics
    .len();
    assert!(warnings > 0);
    assert_eq!(code("warn", at_most(warnings)), 0);
    assert_eq!(code("warn", at_most(warnings - 1)), 1);
    assert_eq!(code("info", at_most(0)), 0, "info never fails a run");
    assert_eq!(code("error", at_most(5)), 1, "errors always do");

    let engine = Engine::new(
        registry(".skip"),
        Config::parse_inline(ALL).unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    let out = engine
        .check(&root(&dir), &["fake/each".to_owned()])
        .unwrap();
    assert_eq!(out.diagnostics[0].severity, Severity::Error);
    assert_eq!(
        out.exit_code(false, false),
        lighthouse_model::exit::INCOMPLETE
    );
    assert_eq!(out.exit_code(true, false), 3);
    assert_eq!(out.exit_code(false, true), 1);
}

#[test]
fn construction_validates_plugins_presets_rules_and_options() {
    let dir = project(&[("x.txt", b"1")]);
    let err = |toml: &str| engine(&dir, toml).err().expect("config is invalid");
    assert!(matches!(
        err("plugins = [\"nope\"]"),
        Error::UnknownPlugin { .. }
    ));
    assert!(matches!(
        err("[languages.typo.testNaming]\nprefix = \"Test\""),
        Error::UnknownLanguage(id) if id == "typo"
    ));
    assert!(matches!(
        err("plugins = [\"fake\"]\nextends = [\"fake/zzz\"]"),
        Error::Spec(_)
    ));
    assert!(matches!(
        err("plugins = [\"fake\"]\n[rules]\n\"fake/zzz\" = \"warn\""),
        Error::UnknownRule(_)
    ));
    assert!(matches!(
        err("[rules]\n\"fake/each\" = \"warn\""),
        Error::PluginNotListed(_)
    ));
    assert!(matches!(
        err(
            "plugins = [\"fake\"]\n[rules]\n\"fake/each\" = { level = \"warn\", params = { bad = 1 } }"
        ),
        Error::Plugin(PluginError::Options { .. })
    ));
    assert!(matches!(
        err(
            "plugins = [\"fake\"]\n[[overrides]]\nrules = { \"fake/each\" = { level = \"warn\", params = { bad = 1 } } }"
        ),
        Error::Plugin(PluginError::Options { .. })
    ));
}

#[test]
fn languages_come_only_from_listed_plugins() {
    let dir = project(&[("x.txt", b"1")]);
    let out = engine(&dir, "[rules]\n")
        .unwrap()
        .check(&root(&dir), &[])
        .unwrap();
    assert!(out.diagnostics.is_empty());
    assert!(out.notices.is_empty());
}

#[test]
fn engine_with_attribute_deadline() {
    let dir = project(&[("a/x.txt", b"1")]);
    let deadline = std::time::Duration::from_secs(60);

    let engine = engine(&dir, ALL).unwrap().with_attribute_deadline(deadline);

    let out = engine
        .check_files(&[PathBuf::from("a/x.txt")], &[])
        .unwrap();
    assert!(
        !out.diagnostics.is_empty(),
        "a deadline limits attributes only"
    );
}

#[test]
fn engine_check_files() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2")]);
    let engine = engine(
        &dir,
        "plugins = [\"fake\"]\n[rules]\n\"fake/each\" = \"error\"\n",
    )
    .unwrap();
    let out = engine
        .check_files(&[PathBuf::from("b/y.txt")], &[])
        .unwrap();
    assert!(!out.diagnostics.is_empty());
    assert!(
        out.diagnostics
            .iter()
            .all(|d| d.file == Path::new("b/y.txt"))
    );
    assert!(engine.check_files(&[], &[]).unwrap().diagnostics.is_empty());
}

#[test]
fn engine_check_gives_the_same_outcome_on_every_run_however_the_rules_interleave() {
    let names: Vec<String> = (0..48).map(|i| format!("d{}/f{i}.txt", i % 7)).collect();
    let files: Vec<(&str, &[u8])> = names.iter().map(|n| (n.as_str(), &b"x"[..])).collect();
    let dir = project(&files);
    let engine = engine(&dir, ALL).unwrap();
    let first = engine.check(&[], &[]).unwrap();
    assert!(first.diagnostics.len() > names.len());

    for _ in 0..8 {
        let again = engine.check(&[], &[]).unwrap();

        assert_eq!(again.diagnostics, first.diagnostics);
        assert_eq!(again.attributes, first.attributes);
        assert_eq!(again.options, first.options);
        assert_eq!(again.notices, first.notices);
        assert_eq!(again.incomplete, first.incomplete);
    }
}

#[test]
fn an_edit_sends_the_unit_it_changed_and_no_other() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2"), ("z.txt", b"3")]);
    let (registry, batches) = batched("!", "!");
    let engine = Engine::new(
        registry,
        Config::parse_inline(ALL).unwrap(),
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap();
    engine.check(&root(&dir), &[]).unwrap();
    std::fs::write(dir.path().join("a/x.txt"), b"changed").unwrap();
    engine.check(&root(&dir), &[]).unwrap();
    engine.check(&root(&dir), &[]).unwrap();
    assert_eq!(*batches.lock().unwrap(), [3, 1]);
}

#[test]
fn a_manifest_that_changes_the_request_has_a_warm_graph_ask_again() {
    // No file is under `tests/`: the fake's answer is clean, so it is kept.
    let dir = project(&[("a.txt", b"1"), ("b.txt", b"2")]);
    let cache = TempDir::new().unwrap();
    let asked = |language: LanguageManifest| {
        let (registry, batches) = batched_as(language, "!", "!");
        let config = Config::parse_inline(ALL).unwrap();
        let catalog = lighthouse_test_support::bundled();
        Engine::new(registry, config, catalog, dir.path())
            .unwrap()
            .with_cache(cache.path().join("cache"), u64::MAX)
            .check(&root(&dir), &[])
            .unwrap();
        std::mem::take(&mut *batches.lock().unwrap())
    };
    let mut other_tests = any_language();
    other_tests.conventions.test_globs = vec!["a.txt".to_owned()];
    let mut other_capabilities = any_language();
    other_capabilities.capabilities = vec![Capability::Calls];

    assert_eq!(asked(any_language()), [2]);
    assert_eq!(asked(any_language()), [0_usize; 0]);
    assert_eq!(asked(other_tests), [2]);
    assert_eq!(asked(other_capabilities), [2]);
}

#[test]
fn timings() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2")]);
    let engine = engine(&dir, ALL).unwrap();

    let timings = engine.check(&[], &[]).unwrap().timings;

    let indexed: Vec<&str> = timings.index.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(indexed, ["any"]);
    let mut ruled: Vec<&str> = timings.rule.iter().map(|(id, _)| id.as_str()).collect();
    ruled.sort_unstable();
    assert_eq!(ruled, ["fake/all", "fake/each"]);
    assert!(timings.rule.windows(2).all(|pair| pair[0].1 >= pair[1].1));
}

#[test]
fn a_providers_phases_are_listed_under_its_index_line_and_summed_over_its_calls() {
    use std::time::Duration;
    let ms = Duration::from_millis;
    let timings = lighthouse_engine::Timings {
        index: vec![("go".to_owned(), ms(30)), ("rust".to_owned(), ms(5))],
        index_phases: vec![
            (
                "go".to_owned(),
                vec![("load".to_owned(), ms(10)), ("analyse".to_owned(), ms(2))],
            ),
            ("go".to_owned(), vec![("load".to_owned(), ms(5))]),
        ],
        ..Default::default()
    };

    let lines = timings.lines(Duration::ZERO, Duration::ZERO);

    let at = lines
        .iter()
        .position(|l| l == "timings: index go 30.0ms")
        .unwrap();
    assert_eq!(
        lines[at + 1],
        "timings: index go: load 15.0ms, analyse 2.0ms"
    );
    assert_eq!(lines[at + 2], "timings: index rust 5.0ms");
}

#[test]
fn outcome_states_report_scope_rules_that_ran_and_subject_attributes() {
    let dir = project(&[("a/x.txt", b"1"), ("b/y.txt", b"2")]);
    let engine = engine(&dir, ALL).unwrap();

    let by_path = engine
        .check(&[dir.path().join("b")], &["fake/each".to_owned()])
        .unwrap();
    assert_eq!(by_path.reported, [PathBuf::from("b")]);
    assert_eq!(by_path.ran, ["fake/each"]);
    let attributes = &by_path.attributes[&by_path.diagnostics[0].fingerprint];
    assert_eq!(attributes["language"], "any");

    let whole = engine.check(&[], &[]).unwrap();
    assert_eq!(whole.reported, [PathBuf::new()]);
    assert_eq!(whole.ran, ["fake/all", "fake/each", "fake/semantic"]);

    let none = engine.check_files(&[], &[]).unwrap();
    assert!(none.reported.is_empty());
    let files = engine.check_files(&["a/x.txt".into()], &[]).unwrap();
    assert_eq!(files.reported, [PathBuf::from("a/x.txt")]);
}

const TEAM: &str = "apiVersion: lighthouse/v1alpha1\nkind: Project\nmetadata:\n  name: fake/p\nspec:\n  rules:\n    fake/each: warn\n";

#[test]
fn active_rules_are_those_a_configuration_enables() {
    let config = |toml: &str| Config::parse_inline(toml).unwrap();
    let team = Catalog::from_local(
        BTreeMap::from([("team.yaml".to_owned(), TEAM.to_owned())]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();
    let overlaid = Catalog::overlay(lighthouse_test_support::bundled(), &team).unwrap();
    let projects = overlaid.projects();
    let from_project = lighthouse_engine::active(
        &config("plugins = [\"fake\"]\nextends = [\"fake/p\"]\n"),
        projects,
    )
    .unwrap();
    assert_eq!(from_project.into_iter().collect::<Vec<_>>(), ["fake/each"]);

    let set_by_entry = lighthouse_engine::active(
        &config("plugins = [\"fake\"]\n[rules]\n\"fake/all\" = \"warn\"\n"),
        projects,
    )
    .unwrap();
    assert_eq!(set_by_entry.into_iter().collect::<Vec<_>>(), ["fake/all"]);

    let unknown = lighthouse_engine::active(&config("extends = [\"nope/p\"]\n"), projects);
    assert!(unknown.is_err());
}

#[test]
fn hash_of_is_the_sha256_hex_the_model_records() {
    assert_eq!(
        lighthouse_protocol::hash::sha256("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn an_overlay_on_a_warm_engine_gives_what_a_fresh_engine_gives() {
    let dir = project(&[("a/x.txt", b"on disk"), ("b/y.txt", b"other")]);
    let warm = engine(&dir, ALL).unwrap();
    let overlays = lighthouse_engine::Overlays::from([("a/x.txt".into(), "overlaid".to_owned())]);
    warm.check(&[], &[]).unwrap();

    let got = warm.check_overlaid(&[], &[], &overlays).unwrap();
    let back = warm.check_project(&[], &[]).unwrap();

    let fresh = |overlays: &lighthouse_engine::Overlays| {
        engine(&dir, ALL)
            .unwrap()
            .check_overlaid(&[], &[], overlays)
            .unwrap()
    };
    let want = fresh(&overlays);
    let plain = fresh(&Default::default());
    assert_eq!(got.project, want.project);
    assert_eq!(got.diagnostics, want.diagnostics);
    assert_eq!(back.project, plain.project);
    assert_eq!(back.diagnostics, plain.diagnostics);
}

#[test]
fn an_overlaid_check_reads_the_overlay_not_the_disk_and_leaves_the_disk_alone() {
    let dir = project(&[("a.txt", b"on disk"), ("b.txt", b"other")]);
    let engine = engine(&dir, ALL).unwrap();
    let overlays = lighthouse_engine::Overlays::from([("a.txt".into(), "overlaid".to_owned())]);

    let out = engine.check_overlaid(&[], &[], &overlays).unwrap();
    let plain = engine.check_project(&[], &[]).unwrap();

    let hash = |o: &lighthouse_engine::Run, f: &str| o.read[Path::new(f)].clone();
    assert_eq!(
        hash(&out, "a.txt"),
        lighthouse_protocol::hash::sha256("overlaid")
    );
    assert_eq!(
        hash(&plain, "a.txt"),
        lighthouse_protocol::hash::sha256("on disk")
    );
    assert_eq!(hash(&out, "b.txt"), hash(&plain, "b.txt"));
    assert_eq!(
        fs::read_to_string(dir.path().join("a.txt")).unwrap(),
        "on disk"
    );
}
