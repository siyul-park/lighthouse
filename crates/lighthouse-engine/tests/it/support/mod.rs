//! What the engine tests share. A toy language: lines of `fn name` are symbols,
//! `TODO` and `BAD` are findings, and `BROKEN` makes a file unanalyzable. A
//! plugin double of what a test gives it.
use std::{cell::Cell, fs, path::Path};

use lighthouse_engine::{Engine, FixBinding, FixPlan, FixedBy};
use lighthouse_model::{
    Diagnostic, Fingerprint, Incomplete, LineIndex, Params, Position, Safety, Severity, Span,
    ucm::{
        Capability, Comment, EditOp, File, FixOutcome, Fragment, Node, Place, Reference,
        ReferenceKind, Requirements, Resolution, Symbol, SymbolId, SymbolKind, Target, Visibility,
    },
};
use lighthouse_model::{RunScope, ucm::Applicability};
use lighthouse_plugin::{
    Checker, CheckerManifest, Context, Error as PluginError, FixRequest, FixRule, Fixer,
    FixerManifest, Fragments, Indexed, LanguageManifest, LanguageProvider, Plugin, PluginManifest,
    Registry, Unit, Workspace,
};
use lighthouse_spec::Config;
use tempfile::TempDir;

/// The language manifest of the toy language: it analyzes overlays.
pub fn toy() -> LanguageManifest {
    LanguageManifest {
        capabilities: vec![lighthouse_model::ucm::Capability::Overlays],
        ordered_declarations: true,
        ..LanguageManifest::new("toy", vec!["**/*.toy".to_owned()])
    }
}

pub struct Toy(pub LanguageManifest);

impl LanguageProvider for Toy {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }

    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, PluginError> {
        let mut out = Indexed::default();
        for unit in units {
            let mut indexed = Fragments::new(unit.id, Vec::new());
            for source in unit.files {
                let (symbols, places): (Vec<_>, Vec<_>) = source
                    .text
                    .lines()
                    .enumerate()
                    .filter_map(|(n, line)| {
                        let name = line.strip_prefix("fn ")?.split_whitespace().next()?;
                        let at = |col: usize| Position {
                            line: u32::try_from(n + 1).unwrap(),
                            col: u32::try_from(col + 1).unwrap(),
                        };
                        let span = Span {
                            start: at(0),
                            end: at(line.len()),
                        };
                        let id = SymbolId::new("m", &[], name, SymbolKind::Function);
                        let place = Place {
                            extent: Some(span),
                            ..Place::new(id.clone(), span)
                        };
                        let symbol = Symbol {
                            id,
                            kind: SymbolKind::Function,
                            visibility: Visibility::Private,
                            owner: None,
                            file: source.file.path.clone(),
                            name: name.to_owned(),
                            optional: false,
                            type_ref: None,
                            embedded: false,
                            implementation: false,
                            implements: Vec::new(),
                        };
                        Some((symbol, place))
                    })
                    .unzip();
                // `call name` refers to the symbol `name` from the function above it;
                // `load name` does too, as the file loads.
                let mut references = Vec::new();
                let mut current = None;
                for (n, line) in source.text.lines().enumerate() {
                    if let Some(name) = line
                        .strip_prefix("fn ")
                        .and_then(|l| l.split_whitespace().next())
                    {
                        current = Some(SymbolId::new("m", &[], name, SymbolKind::Function));
                    }
                    let loads = line.starts_with("load ");
                    let target = line
                        .strip_prefix("call ")
                        .or_else(|| line.strip_prefix("load "))
                        .and_then(|l| l.split_whitespace().next());
                    if let (Some(from), Some(name)) = (&current, target) {
                        let at = |col: usize| Position {
                            line: u32::try_from(n + 1).unwrap(),
                            col: u32::try_from(col + 1).unwrap(),
                        };
                        references.push(Reference {
                            kind: if loads {
                                ReferenceKind::Read
                            } else {
                                ReferenceKind::Call
                            },
                            from: Node::Symbol(from.clone()),
                            to: Target::Resolved(Node::Symbol(SymbolId::new(
                                "m",
                                &[],
                                name,
                                SymbolKind::Function,
                            ))),
                            resolution: Resolution::Semantic,
                            span: Span {
                                start: at(0),
                                end: at(line.len()),
                            },
                            when: if loads {
                                lighthouse_model::ucm::When::Load
                            } else {
                                Default::default()
                            },
                            external: false,
                            arguments: Vec::new(),
                        });
                    }
                }
                if source.text.contains("BROKEN") {
                    indexed
                        .incomplete
                        .push(Incomplete::new(source.file.path.clone(), "cannot parse"));
                }
                if source.text.contains("PARTIAL") {
                    indexed
                        .incomplete
                        .push(Incomplete::new(None, "the provider stopped"));
                }
                indexed.fragments.push(Fragment {
                    files: vec![File {
                        ..source.file.clone()
                    }],
                    comments: line_comments(&source.file.path, source.text),
                    symbols,
                    places,
                    references,
                    ..Fragment::default()
                });
            }
            out.units.push(indexed);
        }
        Ok(out)
    }
}

/// The `//` lines of `text`, each a comment.
fn line_comments(file: &Path, text: &str) -> Vec<Comment> {
    let lines = text.lines().zip(1..);
    lines
        .filter(|(line, _)| line.starts_with("//"))
        .map(|(line, n)| Comment {
            file: file.to_owned(),
            span: Span {
                start: Position { line: n, col: 1 },
                end: Position {
                    line: n,
                    col: u32::try_from(line.len() + 1).unwrap(),
                },
            },
            text: line.to_owned(),
            attached_to: None,
        })
        .collect()
}

/// Flags every occurrence of a word as an error.
pub struct Word {
    manifest: CheckerManifest,
    word: &'static str,
}

impl Word {
    pub fn new(id: &str, word: &'static str) -> Self {
        Self {
            manifest: CheckerManifest {
                id: id.to_owned(),
                uid: None,
                severity: Severity::Error,
                scope: RunScope::File,
                description: String::new(),
                docs: String::new(),
                capabilities: Vec::new(),
                applicability: Applicability::default(),
                digest: None,
                tools: Vec::new(),
            },
            word,
        }
    }
    /// The rule, needing `capability` of the provider of the files it judges.
    #[must_use]
    pub fn requiring(mut self, capability: lighthouse_model::ucm::Capability) -> Self {
        self.manifest.capabilities.push(capability);
        self
    }
}

impl Checker for Word {
    fn manifest(&self) -> &CheckerManifest {
        &self.manifest
    }

    fn validate(&self, _: &Params) -> Result<(), PluginError> {
        Ok(())
    }

    fn check(&self, ctx: &Context, _: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let (file, text) = ctx
            .file
            .ok_or_else(|| PluginError::Failed("no file".into()))?;
        let index = LineIndex::new(text.get());
        Ok(text
            .get()
            .match_indices(self.word)
            .enumerate()
            .map(|(n, (at, _))| {
                let span = Span {
                    start: index.position(at),
                    end: index.position(at + self.word.len()),
                };
                Diagnostic::new(
                    &self.manifest.id,
                    Severity::Error,
                    format!("{} found", self.word),
                    &file.path,
                    span,
                    Fingerprint::new(&self.manifest.id, &file.path.to_string_lossy(), "")
                        .occurrence(n),
                )
            })
            .collect())
    }
}

/// Replaces the flagged word with `with`.
pub fn rewrite(id: &str, with: &'static str, safety: Safety, requires: &[Capability]) -> Fixes {
    let manifest = FixerManifest {
        id: id.to_owned(),
        requires: requires.to_vec(),
    };
    Fixes::new(manifest, move |request: &FixRequest| {
        Ok(FixOutcome::Proposed {
            description: format!("replace with {}", with),
            ops: vec![EditOp::Replace {
                file: request.file.to_owned(),
                span: request.finding.unwrap().span,
                text: with.to_owned(),
            }],
            safety: safety,
        })
    })
}

/// Rewrites the whole line of the finding, so findings of one line propose
/// the same edit.
pub fn line(id: &str) -> Fixes {
    Fixes::new(fixer(id), move |request: &FixRequest| {
        let line = request.finding.unwrap().span.start.line;
        let text = request
            .text
            .lines()
            .nth(line as usize - 1)
            .unwrap_or_default();
        let at = |col: usize| Position {
            line,
            col: u32::try_from(col + 1).unwrap(),
        };
        Ok(FixOutcome::Proposed {
            description: "rewrite the line".to_owned(),
            ops: vec![EditOp::Replace {
                file: request.file.to_owned(),
                span: Span {
                    start: at(0),
                    end: at(text.len()),
                },
                text: text.replace("TODO", "DONE"),
            }],
            safety: Safety::Safe,
        })
    })
}

/// Rewrites the finding and then the lines it is given, whole, in any file: a
/// change of a declaration and of the places that refer to it.
pub fn spread(
    id: &str,
    lines: &'static [(&'static str, u32, &'static str, &'static str)],
) -> Fixes {
    Fixes::new(fixer(id), move |request: &FixRequest| {
        let line = |file: &str, n: u32, old: &str, text: &str| EditOp::Replace {
            file: file.into(),
            span: Span {
                start: Position { line: n, col: 1 },
                end: Position {
                    line: n,
                    col: u32::try_from(old.len() + 1).unwrap(),
                },
            },
            text: text.to_owned(),
        };
        let mut ops = vec![EditOp::Replace {
            file: request.file.to_owned(),
            span: request.finding.unwrap().span,
            text: "DONE".to_owned(),
        }];
        ops.extend(
            lines
                .iter()
                .map(|(file, n, old, text)| line(file, *n, old, text)),
        );
        Ok(FixOutcome::Proposed {
            description: "change a declaration and its places".to_owned(),
            ops,
            safety: Safety::Safe,
        })
    })
}

/// A rule that judges as its closure does, with any params.
pub struct Checks {
    manifest: CheckerManifest,
    check: Box<Check>,
}

type Check = dyn Fn(&Context, &Params) -> Result<Vec<Diagnostic>, PluginError> + Send + Sync;

impl Checks {
    pub fn new(
        manifest: CheckerManifest,
        check: impl Fn(&Context, &Params) -> Result<Vec<Diagnostic>, PluginError>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            manifest,
            check: Box::new(check),
        }
    }
}

impl Checker for Checks {
    fn manifest(&self) -> &CheckerManifest {
        &self.manifest
    }

    fn validate(&self, _: &Params) -> Result<(), PluginError> {
        Ok(())
    }

    fn check(&self, ctx: &Context, params: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        (self.check)(ctx, params)
    }
}

/// A fixer that proposes what its closure does.
pub struct Fixes {
    manifest: FixerManifest,
    fix: Box<Fix>,
}

type Fix = dyn Fn(&FixRequest) -> Result<FixOutcome, PluginError> + Send + Sync;

impl Fixes {
    pub fn new(
        manifest: FixerManifest,
        fix: impl Fn(&FixRequest) -> Result<FixOutcome, PluginError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            manifest,
            fix: Box::new(fix),
        }
    }
}

impl Fixer for Fixes {
    fn manifest(&self) -> &FixerManifest {
        &self.manifest
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, PluginError> {
        (self.fix)(request)
    }
}

/// Replaces the flagged word with `DONE`, but with `BAD` in `b.toy`, which
/// the checks find worse.
pub fn bad_in_b(id: &str, safety: Safety) -> Fixes {
    Fixes::new(fixer(id), move |request: &FixRequest| {
        let broken = request.file == Path::new("b.toy");
        Ok(FixOutcome::Proposed {
            description: "replace".to_owned(),
            ops: vec![EditOp::Replace {
                file: request.file.to_owned(),
                span: request.finding.unwrap().span,
                text: if broken { "BAD" } else { "DONE" }.to_owned(),
            }],
            safety,
        })
    })
}

/// The manifest of a fixer that needs nothing of a provider.
pub fn fixer(id: &str) -> FixerManifest {
    FixerManifest {
        id: id.to_owned(),
        requires: Vec::new(),
    }
}

/// A plugin of what a test gives it. It is registered once: registering takes
/// what it holds.
pub struct Double {
    pub manifest: PluginManifest,
    pub languages: Cell<Vec<Box<dyn LanguageProvider>>>,
    pub checkers: Cell<Vec<Box<dyn Checker>>>,
    pub fixers: Cell<Vec<Box<dyn Fixer>>>,
}

impl Double {
    /// The plugin `id` of the toy language with `rules` and `fixers`.
    pub fn new(id: &str, checkers: Vec<Box<dyn Checker>>, fixers: Vec<Box<dyn Fixer>>) -> Self {
        Self {
            manifest: PluginManifest {
                id: id.to_owned(),
                version: "0".to_owned(),
            },
            languages: Cell::new(vec![Box::new(Toy(toy()))]),
            checkers: Cell::new(checkers),
            fixers: Cell::new(fixers),
        }
    }

    /// The plugin with `languages` in place of the toy one.
    pub fn with_languages(self, languages: Vec<Box<dyn LanguageProvider>>) -> Self {
        Self {
            languages: Cell::new(languages),
            ..self
        }
    }
}

/// The registry of `plugins`.
pub fn registry_of(plugins: &[Double]) -> Registry {
    let mut registry = Registry::default();
    for plugin in plugins {
        registry.register(plugin).unwrap();
    }
    registry
}

impl Plugin for Double {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        self.languages.take()
    }

    fn checkers(&self) -> Vec<Box<dyn Checker>> {
        self.checkers.take()
    }

    fn fixers(&self) -> Vec<Box<dyn Fixer>> {
        self.fixers.take()
    }
}

/// The rules `fake/todo` and `fake/bad`.
pub fn words() -> Vec<Box<dyn Checker>> {
    vec![
        Box::new(Word::new("fake/todo", "TODO")),
        Box::new(Word::new("fake/bad", "BAD")),
    ]
}

/// The plugin `fake`: [`words`] and the fixers the fix tests share.
pub fn fake() -> Double {
    Double::new("fake", words(), shared_fixers())
}

pub fn shared_fixers() -> Vec<Box<dyn Fixer>> {
    vec![
        Box::new(rewrite("fake/to-done", "DONE", Safety::Safe, &[])),
        Box::new(rewrite("fake/to-bad", "BAD", Safety::Safe, &[])),
        Box::new(rewrite("fake/to-broken", "BROKEN", Safety::Safe, &[])),
        Box::new(rewrite(
            "fake/to-done-claimed-safe",
            "DONE",
            Safety::Safe,
            &[],
        )),
        Box::new(line("fake/line")),
        Box::new(spread(
            "fake/callers",
            &[
                ("a.toy", 1, "fn a", "fn a 2"),
                ("b.toy", 2, "call a", "call a 2"),
                ("c.toy", 2, "call a", "call a 2"),
            ],
        )),
        Box::new(spread(
            "fake/transitive",
            &[
                ("a.toy", 1, "fn a", "fn a 2"),
                ("b.toy", 1, "fn b", "fn b 2"),
                ("e.toy", 2, "call b", "call b 2"),
            ],
        )),
        Box::new(spread(
            "fake/unrelated",
            &[
                ("a.toy", 1, "fn a", "fn a 2"),
                ("d.toy", 1, "fn d", "fn d 2"),
            ],
        )),
        Box::new(rewrite(
            "fake/needs-extent",
            "DONE",
            Safety::Safe,
            &[Capability::Extent],
        )),
    ]
}

/// The engine of `dir` with `plugins` and the lines `levels` of `[rules]`.
pub fn engine_of(dir: &TempDir, plugins: &[Double], levels: &str) -> Engine {
    let ids: Vec<&str> = plugins.iter().map(|p| p.manifest.id.as_str()).collect();
    let config = Config::parse_inline(&format!("plugins = {ids:?}\n[rules]\n{levels}")).unwrap();
    Engine::new(
        registry_of(plugins),
        config,
        lighthouse_test_support::bundled(),
        dir.path(),
    )
    .unwrap()
}

/// The engine of the plugin [`fake`], with `extra` after its levels.
pub fn engine(dir: &TempDir, extra: &str) -> Engine {
    let levels = "\"fake/todo\" = \"error\"\n\"fake/bad\" = \"error\"";
    engine_of(dir, &[fake()], &format!("{levels}\n{extra}"))
}

pub fn project(text: &str) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.toy"), text).unwrap();
    dir
}

pub fn plan(fixer: &str, cap: Safety) -> FixPlan {
    plan_of("fake/todo", fixer, cap)
}

/// A plan that fixes `rule` with `fixer`, up to `cap`.
pub fn plan_of(rule: &str, fixer: &str, cap: Safety) -> FixPlan {
    let mut plan = FixPlan::default();
    plan.insert(
        rule,
        FixBinding {
            fixer: FixedBy::Fixer(fixer.to_owned()),
            cap,
            languages: Vec::new(),
            rule: FixRule {
                id: rule.to_owned(),
                requirement: String::new(),
                context: String::new(),
            },
            requirements: Requirements::default(),
            by: "cel",
        },
    );
    plan
}

/// A project of `a.toy`, whose `a` is called by `b` in `b.toy` and `c` in
/// `c.toy`; `b` is called by `e` in `e.toy`; `d.toy` refers to nothing.
pub fn callers() -> TempDir {
    let dir = project("fn a\nTODO here\n");
    for (file, text) in [
        ("b.toy", "fn b\ncall a\n"),
        ("c.toy", "fn c\ncall a\n"),
        ("d.toy", "fn d\n"),
        ("e.toy", "fn e\ncall b\n"),
    ] {
        fs::write(dir.path().join(file), text).unwrap();
    }
    dir
}

pub fn read(dir: &TempDir, file: &str) -> String {
    fs::read_to_string(dir.path().join(file)).unwrap()
}

pub fn text(dir: &TempDir) -> String {
    fs::read_to_string(dir.path().join("a.toy")).unwrap()
}

/// How many whole checks each round of a fix run made, as (round, checks).
pub fn checks_per_round(report: &lighthouse_engine::FixReport) -> Vec<(usize, usize)> {
    let mut counts: std::collections::BTreeMap<usize, usize> = std::collections::BTreeMap::new();
    for (round, _) in &report.timings.checks {
        *counts.entry(*round).or_default() += 1;
    }
    counts.into_iter().collect()
}

/// A fragment of each file of `units` that says nothing of it.
pub fn blank(units: &[Unit]) -> Indexed {
    Indexed {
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
    }
}

pub fn copy(from: &Path, to: &Path) {
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            fs::create_dir_all(&target).unwrap();
            copy(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}
