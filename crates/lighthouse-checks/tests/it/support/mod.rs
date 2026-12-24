//! A synthetic project: symbols, edges and attributes written directly in the code
//! model, checked through the whole engine with one rule.
#![allow(dead_code)]

use std::{collections::BTreeMap, fs, path::Path, sync::Arc};

use lighthouse_checks::Checks;
use lighthouse_engine::{Engine, Planted, RuleTester};
use lighthouse_model::{
    Position, Span,
    ucm::{
        Capability, Comment, File, Flow, Fragment, FunctionSummary, Module, Node, Place, Reference,
        ReferenceKind, Resolution, Symbol, SymbolId, SymbolKind, Target, Visibility,
    },
};
use lighthouse_plugin::{
    Comments, Conventions, Error, Fragments, Indexed, LanguageManifest, LanguageProvider, Plugin,
    PluginManifest, Registry, TestNaming, Unit, Workspace,
};
use lighthouse_spec::Catalog;
use lighthouse_spec::Config;
use serde_json::{Value, json};

/// Reads a UCM fragment as JSON, the way an out-of-process provider would send it.
struct Wire(LanguageManifest);

impl LanguageProvider for Wire {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }
    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, Error> {
        let units = units
            .iter()
            .map(|unit| {
                let fragments = unit
                    .files
                    .iter()
                    .map(|source| {
                        serde_json::from_str(source.text).map_err(|e| Error::Failed(e.to_string()))
                    })
                    .collect::<Result<_, _>>()?;
                Ok(Fragments::new(unit.id, fragments))
            })
            .collect::<Result<_, Error>>()?;
        Ok(Indexed {
            units,
            ..Indexed::default()
        })
    }
}

struct Fixture(PluginManifest);

impl Fixture {
    fn new() -> Self {
        Self(PluginManifest {
            id: "fixture".to_owned(),
            version: "0".to_owned(),
        })
    }
}

impl Plugin for Fixture {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    // The world is a Go project in a made-up syntax, with files of a Python-like
    // language (`.pyu`, tests in `*_pytest.pyu`, `test_` names in snake case)
    // when a test asks for them: rules apply to the languages they list.
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        let go = LanguageManifest {
            capabilities: vec![Capability::Overlays, Capability::Calls],
            conventions: Conventions {
                test_globs: vec!["**/*_test.ucm".to_owned()],
                ..Conventions::default()
            },
            ..LanguageManifest::new("go", vec!["**/*.ucm".to_owned()])
        }
        .with_comments(Comments::line("//").with_block("/*", "*/"));
        let python = LanguageManifest {
            capabilities: vec![Capability::Calls],
            conventions: Conventions {
                test_globs: vec!["**/*_pytest.pyu".to_owned()],
                test_naming: TestNaming {
                    prefix: "test_".to_owned(),
                    snake_case: true,
                    ..TestNaming::default()
                },
            },
            ..LanguageManifest::new("python", vec!["**/*.pyu".to_owned()])
        };
        vec![Box::new(Wire(go)), Box::new(Wire(python))]
    }
}

/// The plugin under test, shared by the tests of one crate.
pub(crate) struct Subject<'a> {
    pub plugin: &'a dyn Plugin,
    pub id: &'a str,
}

#[derive(Default)]
pub(crate) struct World {
    pub files: BTreeMap<String, bool>,
    pub symbols: Vec<Symbol>,
    /// The place of each symbol, in the order of `symbols`.
    pub places: Vec<Place>,
    pub references: Vec<Reference>,
    pub summaries: Vec<FunctionSummary>,
    pub comments: Vec<Comment>,
    pub modules: Vec<Module>,
    /// `(importer, imported)` module paths, as import edges of the model.
    pub imports: Vec<(String, String)>,
    /// Imports written in a file of their own, which need not declare anything.
    pub file_imports: Vec<FileImport>,
    /// The `[languages.go] testNaming` the project sets, over what the
    /// language declares.
    pub naming: Option<Value>,
    /// The params the project sets for attributes: `{ "<id>": { "<param>": .. } }`.
    pub attributes: Option<Value>,
    /// The params the project sets for attributes at the files a glob matches:
    /// `(glob, { "<id>": { "<param>": .. } })`, in order.
    pub overrides: Vec<(String, Value)>,
    /// Files of the project that are no code, by path.
    pub raw: BTreeMap<String, String>,
}

/// An import edge of module `from` to module `to` that comes from `file`,
/// at `line` when the provider reports sites.
pub(crate) struct FileImport {
    file: String,
    from: String,
    to: String,
    line: Option<u32>,
}

pub(crate) fn at(line: u32) -> Span {
    let p = Position { line, col: 1 };
    Span { start: p, end: p }
}

impl World {
    pub(crate) fn symbol(
        &mut self,
        module: &str,
        name: &str,
        kind: SymbolKind,
        file: &str,
    ) -> Symbol {
        self.files.entry(file.to_owned()).or_insert(false);
        let line = u32::try_from(self.symbols.len()).unwrap() + 1;
        let symbol = Symbol {
            id: SymbolId::new(module, &[], name, kind),
            kind,
            visibility: Visibility::Public,
            owner: None,
            file: file.into(),
            name: name.to_owned(),
            optional: false,
            type_ref: None,
            embedded: false,
            implementation: false,
            implements: Vec::new(),
        };
        self.places.push(Place::new(symbol.id.clone(), at(line)));
        self.symbols.push(symbol.clone());
        symbol
    }

    /// A member of `owner`, such as a method.
    pub(crate) fn member(
        &mut self,
        owner: &Symbol,
        name: &str,
        kind: SymbolKind,
        file: &str,
    ) -> Symbol {
        let mut symbol = self.symbol(owner.id.module(), name, kind, file);
        symbol.id = SymbolId::new(owner.id.module(), &[owner.name.as_str()], name, kind);
        symbol.owner = Some(owner.id.clone());
        *self.symbols.last_mut().unwrap() = symbol.clone();
        if matches!(kind, SymbolKind::Method | SymbolKind::Function) {
            self.summarize(&symbol, 1, &[]);
        }
        symbol
    }

    pub(crate) fn func(&mut self, module: &str, name: &str, file: &str) -> Symbol {
        let symbol = self.symbol(module, name, SymbolKind::Function, file);
        self.summarize(&symbol, 1, &[]);
        symbol
    }

    /// The line a symbol of the world is declared on.
    pub(crate) fn line_of(&self, symbol: &Symbol) -> u32 {
        let at = self.symbols.iter().position(|s| s.id == symbol.id).unwrap();
        self.places[at].span.start.line
    }

    /// Marks the symbol as one that implements a method a trait or interface
    /// declares.
    pub(crate) fn implement(&mut self, id: &SymbolId) {
        self.symbols
            .iter_mut()
            .find(|s| s.id == *id)
            .unwrap()
            .implementation = true;
    }

    pub(crate) fn private(&mut self, symbol: &Symbol) {
        self.symbols
            .iter_mut()
            .find(|s| s.id == symbol.id)
            .unwrap()
            .visibility = Visibility::Private;
    }

    pub(crate) fn summarize(&mut self, symbol: &Symbol, statements: u32, flow: &[Flow]) {
        self.summaries.retain(|s| s.symbol != symbol.id);
        self.summaries.push(FunctionSummary {
            symbol: symbol.id.clone(),
            max_nesting: flow.iter().map(|f| f.nesting + 1).max().unwrap_or(0),
            statements,
            top_level: 1,
            params: 0,
            returns: 0,
            tokens: 0,
            flow: flow.to_vec(),
            forwards_to: None,
            signature: Default::default(),
            events: Vec::new(),
            constructs: false,
        });
    }

    /// `function` takes a parameter written `text`.
    pub(crate) fn param(&mut self, function: &Symbol, text: &str) {
        let summary = self
            .summaries
            .iter_mut()
            .find(|s| s.symbol == function.id)
            .unwrap();
        summary.params += 1;
        summary
            .signature
            .params
            .push(lighthouse_model::ucm::TypeRef {
                text: text.to_owned(),
                symbol: None,
                exported: None,
            });
    }

    /// `function` takes a `ty` as a parameter: its signature names it and,
    /// as a provider that states references in signatures does, it holds a
    /// `type` reference to it.
    pub(crate) fn takes(&mut self, function: &Symbol, ty: &Symbol) {
        let named = ty.id.qualified();
        let summary = self
            .summaries
            .iter_mut()
            .find(|s| s.symbol == function.id)
            .unwrap();
        summary.params += 1;
        summary
            .signature
            .params
            .push(lighthouse_model::ucm::TypeRef {
                text: ty.name.clone(),
                symbol: Some(named.to_owned()),
                exported: None,
            });
        let line = self.line_of(function);
        self.edge_at(ReferenceKind::Type, function, ty, line);
    }

    pub(crate) fn edge(&mut self, kind: ReferenceKind, from: &Symbol, to: &Symbol) {
        self.references.push(Reference {
            kind,
            from: Node::Symbol(from.id.clone()),
            to: Target::Path(to.id.as_str().to_owned()),
            resolution: Resolution::Syntactic,
            span: Span::at(1, 1),
            when: Default::default(),
            external: false,
            arguments: Vec::new(),
        });
    }

    /// The type `ty` implements the interface.
    pub(crate) fn implements(&mut self, ty: &Symbol, interface: &Symbol) {
        let at = self.symbols.iter().position(|s| s.id == ty.id).unwrap();
        self.symbols[at]
            .implements
            .push(Target::Path(interface.id.as_str().to_owned()));
    }

    /// Module `from` imports module `to`.
    pub(crate) fn import(&mut self, from: &str, to: &str) {
        self.imports.push((from.to_owned(), to.to_owned()));
    }

    /// Module `from` imports module `to` in `file`, at `line` when given. The
    /// file need not declare a symbol.
    pub(crate) fn import_in(&mut self, file: &str, from: &str, to: &str, line: Option<u32>) {
        self.files.entry(file.to_owned()).or_insert(false);
        self.file_imports.push(FileImport {
            file: file.to_owned(),
            from: from.to_owned(),
            to: to.to_owned(),
            line,
        });
    }

    /// An edge from `from` to `to`, at `line` of the file of `from`.
    pub(crate) fn edge_at(&mut self, kind: ReferenceKind, from: &Symbol, to: &Symbol, line: u32) {
        self.edge(kind, from, to);
        self.references.last_mut().unwrap().span = at(line);
    }

    pub(crate) fn forward(&mut self, from: &Symbol, to: &Symbol) {
        let summary = self
            .summaries
            .iter_mut()
            .find(|s| s.symbol == from.id)
            .unwrap();
        summary.forwards_to = Some(Target::Path(to.id.as_str().to_owned()));
    }

    /// A comment on `line` of `file`.
    pub(crate) fn comment(&mut self, file: &str, line: u32, text: &str) {
        self.files.entry(file.to_owned()).or_insert(false);
        self.comments.push(Comment {
            file: file.into(),
            span: at(line),
            text: text.to_owned(),
            attached_to: None,
        });
    }

    /// A test that uses `targets`.
    pub(crate) fn test_case(&mut self, test: &Symbol, targets: &[&Symbol]) {
        for target in targets {
            self.edge(ReferenceKind::Call, test, target);
        }
    }

    /// Declares module `path` with the name the language gives it.
    pub(crate) fn module(&mut self, path: &str, name: Option<&str>, test_of: Option<&str>) {
        self.modules.push(Module {
            path: path.to_owned(),
            name: name.map(str::to_owned),
            test_of: test_of.map(str::to_owned),
            language: None,
            example: false,
        });
    }

    /// Declares module `path` as code of `language` that a host file holds.
    pub(crate) fn module_in(&mut self, path: &str, language: &str) {
        self.modules.push(Module {
            path: path.to_owned(),
            name: None,
            test_of: None,
            language: Some(language.to_owned()),
            example: false,
        });
    }

    /// A function of `module` in `file`.
    pub(crate) fn symbol_in(&mut self, module: &str, name: &str, file: &str) -> Symbol {
        self.func(module, name, file)
    }

    pub(crate) fn check(&self, rule: &str, params: Value) -> Vec<(String, u32)> {
        let design = Checks::new(
            &lighthouse_test_support::composition(),
            "design",
            lighthouse_test_support::bundled(),
        )
        .unwrap();
        self.check_in(
            &Subject {
                plugin: &design,
                id: "design",
            },
            rule,
            params,
        )
    }

    pub(crate) fn check_in(
        &self,
        subject: &Subject,
        rule: &str,
        params: Value,
    ) -> Vec<(String, u32)> {
        self.diagnose_in(subject, rule, params)
            .iter()
            .map(|d| (d.file.to_string_lossy().into_owned(), d.span.start.line))
            .collect()
    }

    /// The messages of what `rule` reports, in report order.
    pub(crate) fn messages(&self, rule: &str, params: Value) -> Vec<String> {
        let design = Checks::new(
            &lighthouse_test_support::composition(),
            "design",
            lighthouse_test_support::bundled(),
        )
        .unwrap();
        let subject = Subject {
            plugin: &design,
            id: "design",
        };
        self.diagnose_in(&subject, rule, params)
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    /// Like [`World::messages`], for a rule of `subject`.
    pub(crate) fn messages_in(&self, subject: &Subject, rule: &str, params: Value) -> Vec<String> {
        self.diagnose_in(subject, rule, params)
            .into_iter()
            .map(|d| d.message)
            .collect()
    }

    /// The symbols `rule` reports its findings about, in report order.
    pub(crate) fn owners(&self, rule: &str, params: Value) -> Vec<Option<String>> {
        let design = Checks::new(
            &lighthouse_test_support::composition(),
            "design",
            lighthouse_test_support::bundled(),
        )
        .unwrap();
        let subject = Subject {
            plugin: &design,
            id: "design",
        };
        self.diagnose_in(&subject, rule, params)
            .into_iter()
            .map(|d| d.symbol)
            .collect()
    }

    /// The fingerprints of what `rule` reports, in report order.
    pub(crate) fn fingerprints(&self, rule: &str, params: Value) -> Vec<String> {
        let design = Checks::new(
            &lighthouse_test_support::composition(),
            "design",
            lighthouse_test_support::bundled(),
        )
        .unwrap();
        let subject = Subject {
            plugin: &design,
            id: "design",
        };
        self.diagnose_in(&subject, rule, params)
            .iter()
            .map(|d| format!("{:?}", d.fingerprint))
            .collect()
    }

    /// The fragment of each file of the world, by path.
    pub(crate) fn fragments(&self) -> Vec<(String, Fragment)> {
        self.files
            .iter()
            .map(|(path, generated)| {
                let python = path.ends_with(".pyu");
                let file = File {
                    path: path.into(),
                    language: if python { "python" } else { "go" }.to_owned(),
                    generated: *generated,
                    test: path.ends_with("_test.ucm") || path.ends_with("_pytest.pyu"),
                    attributes: Default::default(),
                    ..Default::default()
                };
                let own = |s: &Symbol| s.file.to_string_lossy() == path.as_str();
                let ids: Vec<&SymbolId> = self
                    .symbols
                    .iter()
                    .filter(|s| own(s))
                    .map(|s| &s.id)
                    .collect();
                let fragment = Fragment {
                    files: vec![file],
                    modules: self.modules.clone(),
                    symbols: self.symbols.iter().filter(|s| own(s)).cloned().collect(),
                    places: self
                        .symbols
                        .iter()
                        .zip(&self.places)
                        .filter(|(s, _)| own(s))
                        .map(|(s, p)| Place {
                            symbol: s.id.clone(),
                            ..p.clone()
                        })
                        .collect(),
                    functions: self
                        .summaries
                        .iter()
                        .filter(|f| ids.contains(&&f.symbol))
                        .cloned()
                        .collect(),
                    references: self
                        .references
                        .iter()
                        .filter(|e| matches!(&e.from, Node::Symbol(id) if ids.contains(&id)))
                        .cloned()
                        .chain(
                            self.imports
                                .iter()
                                .filter(|(from, _)| ids.iter().any(|id| id.module() == from))
                                .map(|(from, to)| Reference {
                                    kind: ReferenceKind::Import,
                                    from: Node::Module(from.clone()),
                                    to: Target::Path(to.clone()),
                                    resolution: Resolution::Syntactic,
                                    span: Span::at(1, 1),
                                    when: Default::default(),
                                    external: false,
                                    arguments: Vec::new(),
                                }),
                        )
                        .chain(
                            self.file_imports
                                .iter()
                                .filter(|i| i.file == *path)
                                .map(|i| Reference {
                                    kind: ReferenceKind::Import,
                                    from: Node::Module(i.from.clone()),
                                    to: Target::Path(i.to.clone()),
                                    resolution: Resolution::Syntactic,
                                    span: i.line.map_or_else(|| Span::at(1, 1), at),
                                    when: Default::default(),
                                    external: false,
                                    arguments: Vec::new(),
                                }),
                        )
                        .collect(),
                    comments: self
                        .comments
                        .iter()
                        .filter(|c| c.file.to_string_lossy() == path.as_str())
                        .cloned()
                        .collect(),
                };
                (path.clone(), fragment)
            })
            .collect()
    }

    /// The world as the engine merges it.
    pub(crate) fn project(&self) -> lighthouse_model::ucm::Project {
        lighthouse_model::ucm::Project::merge(self.fragments().into_iter().map(|(_, f)| f))
    }

    fn diagnose_in(
        &self,
        subject: &Subject,
        rule: &str,
        params: Value,
    ) -> Vec<lighthouse_model::Diagnostic> {
        self.diagnose_with(lighthouse_test_support::bundled(), subject, rule, params)
    }

    /// Runs `rule` of `subject`, described by `catalog`, over the world.
    pub(crate) fn diagnose_with(
        &self,
        catalog: &Catalog,
        subject: &Subject,
        rule: &str,
        params: Value,
    ) -> Vec<lighthouse_model::Diagnostic> {
        self.try_diagnose_with(catalog, subject, rule, params)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// Like [`World::diagnose_with`], and the reason when the run left notices
    /// or did not finish.
    pub(crate) fn try_diagnose_with(
        &self,
        catalog: &Catalog,
        subject: &Subject,
        rule: &str,
        params: Value,
    ) -> Result<Vec<lighthouse_model::Diagnostic>, String> {
        self.try_run(catalog, &[(subject, rule)], params)
            .map(|run| run.diagnostics)
    }

    /// The engine over the world written to `dir`, with the `rules` (each of
    /// a `subject`) at `warn` with `params` each.
    fn engine(
        &self,
        catalog: &Catalog,
        rules: &[(&Subject, &str)],
        params: Value,
        dir: &tempfile::TempDir,
    ) -> Engine {
        for (path, fragment) in self.fragments() {
            let target = dir.path().join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, serde_json::to_string(&fragment).unwrap()).unwrap();
        }
        for (path, text) in &self.raw {
            let target = dir.path().join(path);
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(target, text).unwrap();
        }
        let mut level = toml::Table::new();
        level.insert("level".to_owned(), "warn".into());
        let mut settings = toml::Table::new();
        for (key, value) in params.as_object().unwrap() {
            settings.insert(key.clone(), toml::Value::try_from(value).unwrap());
        }
        if !settings.is_empty() {
            level.insert("params".to_owned(), settings.into());
        }
        let mut table = toml::Table::new();
        for (_, rule) in rules {
            table.insert((*rule).to_owned(), level.clone().into());
        }
        let mut plugins = vec!["fixture"];
        plugins.extend(rules.iter().map(|(subject, _)| subject.id));
        plugins.dedup();
        let mut root = toml::Table::new();
        root.insert("plugins".to_owned(), plugins.into());
        root.insert("rules".to_owned(), table.into());
        if let Some(attributes) = &self.attributes {
            root.insert("attributes".to_owned(), attribute_settings(attributes));
        }
        if !self.overrides.is_empty() {
            let overrides = self.overrides.iter().map(|(glob, attributes)| {
                let mut table = toml::Table::new();
                table.insert("files".to_owned(), vec![glob.clone()].into());
                table.insert("attributes".to_owned(), attribute_settings(attributes));
                toml::Value::Table(table)
            });
            root.insert("overrides".to_owned(), overrides.collect::<Vec<_>>().into());
        }
        if let Some(naming) = &self.naming {
            let mut wire = toml::Table::new();
            wire.insert(
                "testNaming".to_owned(),
                toml::Value::try_from(naming).unwrap(),
            );
            let mut languages = toml::Table::new();
            languages.insert("go".to_owned(), wire.into());
            root.insert("languages".to_owned(), languages.into());
        }
        let config = Config::parse_inline(&root.to_string()).unwrap();
        let mut registry = Registry::default();
        registry.register(&Fixture::new()).unwrap();
        let mut seen = Vec::new();
        for (subject, _) in rules {
            if !seen.contains(&subject.id) {
                seen.push(subject.id);
                registry.register(subject.plugin).unwrap();
            }
        }
        Engine::new(registry, config, catalog, dir.path()).unwrap()
    }

    /// The run of the `rules` over the world, whatever it left notices about.
    pub(crate) fn run_with_notices(
        &self,
        catalog: &Catalog,
        rules: &[(&Subject, &str)],
        params: Value,
    ) -> lighthouse_engine::Run {
        let dir = tempfile::tempdir().unwrap();
        let engine = self.engine(catalog, rules, params, &dir);
        let ids: Vec<String> = rules.iter().map(|(_, rule)| (*rule).to_owned()).collect();
        engine.check(&[], &ids).unwrap()
    }

    /// The subjects the `rules` suspect and leave to a model, over the world:
    /// the run keeps every candidate and asks no model.
    pub(crate) fn candidates(
        &self,
        catalog: &Catalog,
        rules: &[(&Subject, &str)],
    ) -> Vec<lighthouse_model::Diagnostic> {
        let dir = tempfile::tempdir().unwrap();
        let engine = self
            .engine(catalog, rules, json!({}), &dir)
            .with_models(lighthouse_engine::ModelOptions::candidates_only());
        let ids: Vec<String> = rules.iter().map(|(_, rule)| (*rule).to_owned()).collect();
        engine.check(&[], &ids).unwrap().reviews
    }

    /// The run of the `rules` over the world written to `dir`, with the
    /// graph kept in `cache`: a run over a changed world after one over the
    /// world as it was is a warm run.
    pub(crate) fn run_cached(
        &self,
        catalog: &Catalog,
        rules: &[(&Subject, &str)],
        dir: &tempfile::TempDir,
        cache: &Path,
    ) -> lighthouse_engine::Run {
        let engine = self
            .engine(catalog, rules, json!({}), dir)
            .with_cache(cache.join("cache"), u64::MAX);
        let ids: Vec<String> = rules.iter().map(|(_, rule)| (*rule).to_owned()).collect();
        engine.check(&[], &ids).unwrap()
    }

    /// Runs the `rules` (each of a `subject`) over the world, with `params`
    /// for each, and gives the whole run.
    pub(crate) fn try_run(
        &self,
        catalog: &Catalog,
        rules: &[(&Subject, &str)],
        params: Value,
    ) -> Result<lighthouse_engine::Run, String> {
        let outcome = self.run_with_notices(catalog, rules, params);
        // A rule with a model arm says that no model was asked; these tests
        // ask none.
        let notices: std::collections::BTreeSet<&String> = outcome
            .notices
            .iter()
            .filter(|notice| !notice.contains("their subjects are left to review"))
            .collect();
        if !notices.is_empty() {
            return Err(format!("{notices:?}"));
        }
        if !outcome.incomplete.is_empty() {
            return Err(format!(
                "the check did not finish: {:?}",
                outcome.incomplete
            ));
        }
        Ok(outcome)
    }

    /// Fixes the findings of `rule` of `subject` over the world, without
    /// writing: what the fix run did.
    pub(crate) fn try_fix(
        &self,
        catalog: &Catalog,
        subject: &Subject,
        rule: &str,
        params: Value,
    ) -> Result<lighthouse_engine::FixReport, String> {
        let dir = tempfile::tempdir().unwrap();
        let engine = self.engine(catalog, &[(subject, rule)], params, &dir);
        let run = lighthouse_engine::FixRun {
            dry_run: true,
            ..Default::default()
        };
        engine
            .fix(&lighthouse_engine::FixPlan::from_catalog(catalog), &run)
            .map_err(|e| e.to_string())
    }

    pub(crate) fn names(&self, found: &[(String, u32)]) -> Vec<String> {
        found
            .iter()
            .map(|(file, line)| {
                self.symbols
                    .iter()
                    .zip(&self.places)
                    .find(|(s, p)| {
                        s.file.to_string_lossy() == file.as_str() && p.span.start.line == *line
                    })
                    .map(|(s, _)| s.name.clone())
                    .unwrap_or_else(|| format!("{file}:{line}"))
            })
            .collect()
    }
}

/// The `[attributes]` table that sets `attributes`.
fn attribute_settings(attributes: &Value) -> toml::Value {
    let mut set = toml::Table::new();
    for (id, params) in attributes.as_object().unwrap() {
        let mut setting = toml::Table::new();
        setting.insert("params".to_owned(), toml::Value::try_from(params).unwrap());
        set.insert(id.clone(), setting.into());
    }
    set.into()
}

/// A tester of the examples of `catalog` over registries from `fresh`, that
/// also plants the local rules an example writes, as `rule test`
/// does.
pub(crate) fn tester<'a>(
    fresh: impl Fn() -> Registry + Send + Sync + 'a,
    catalog: &'a Catalog,
) -> RuleTester<'a> {
    let fresh = Arc::new(fresh);
    let own = Arc::clone(&fresh);
    let comp = lighthouse_test_support::composition();
    let cel = comp.cel().clone();
    let plant = Box::new(move |files| {
        let (registry, catalog) = lighthouse_checks::planted(&comp, fresh(), catalog, files)?;
        Ok(Planted { registry, catalog })
    });
    let orders = Arc::new(move |rule: &lighthouse_spec::Rule| {
        lighthouse_logic::decidability(&cel, rule).decidability
            == lighthouse_logic::Decidability::Order
    });
    RuleTester::new(move || own(), catalog)
        .version_files(lighthouse_test_support::version_files())
        .planting(plant, orders)
}
