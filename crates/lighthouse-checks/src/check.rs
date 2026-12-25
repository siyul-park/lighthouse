//! The check a rule's `check` block compiles into: a CEL expression over the code
//! model, or a program.
//! The rule supplies id, severity, scope, params and the examples that
//! `lighthouse rule test` runs.

use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use lighthouse_model::{Diagnostic, Params, RunScope, ucm::Requirements};

use lighthouse_plugin::{Checker, CheckerManifest, Context, Error as PluginError, Reads};
use lighthouse_protocol::hash;
use lighthouse_spec::{self as spec, SubjectKind};
use serde_json::{Map, Value};

use crate::{
    Composition, Error,
    cel_checker::CelChecker,
    command::{self, CommandChecker},
    library::{self, Absent},
    manifest::{checker_manifest, rule_params, validate_params},
    native::class_of,
};

/// A checker built from a catalog rule and its check blocks.
#[derive(Clone)]
pub(crate) struct RuleChecker {
    meta: CheckerManifest,
    rule: spec::Rule,
    kinds: Arc<Kinds>,
    libraries: BTreeMap<String, String>,
}

/// The blocks of a rule, compiled, and which files each judges. A CEL block
/// (or a model block, which stands on one) is routed by language here; the
/// command blocks are routed by their own [`CommandChecker`].
struct Kinds {
    cels: ByLanguage<Arc<CelChecker>>,
    command: Option<Arc<CommandChecker>>,
}

/// The blocks of one kind of a rule, by the language they serve: the rule's
/// own, and the one of each language that gives a block of its own, `None`
/// when that block is of another kind (or a model nothing runs): the rule's
/// own then does not serve the language.
pub(crate) struct ByLanguage<T> {
    pub(crate) default: Option<T>,
    pub(crate) languages: BTreeMap<String, Option<T>>,
}

impl<T> ByLanguage<T> {
    /// The block that serves `language`.
    pub(crate) fn of(&self, language: &str) -> Option<&T> {
        match self.languages.get(language) {
            Some(own) => own.as_ref(),
            None => self.default.as_ref(),
        }
    }

    /// Every block.
    pub(crate) fn all(&self) -> impl Iterator<Item = &T> {
        self.default
            .iter()
            .chain(self.languages.values().filter_map(Option::as_ref))
    }
}

impl RuleChecker {
    /// Compiles the blocks of `rule`'s check; `None` for a rule that no
    /// program checks here (`judged`) or that has none.
    pub(crate) fn new(comp: &Composition, rule: &spec::Rule) -> Result<Option<Self>, Error> {
        let id = rule.id();
        if !rule.has_check() {
            return Ok(None);
        }
        let default = match &rule.check {
            Some(check) => cel_checker(comp, rule, check, "")?,
            None => None,
        };
        let mut languages = BTreeMap::new();
        // A language that gives a check or a fix has the check that judges
        // it compiled under its own key: what it reads is what its pair of
        // blocks reads.
        for (language, spec) in &rule.languages {
            if spec.check.is_none() && spec.fix.is_none() {
                continue;
            }
            if let Some(check) = rule.check_in(language) {
                languages.insert(language.clone(), cel_checker(comp, rule, check, language)?);
            }
        }
        let command = match command::Arms::new(rule)? {
            Some(arms) => {
                let bundled = rule.bundled(
                    comp.bundled()
                        .map_err(|e| Error::invalid(id, e.to_string()))?,
                );
                Some(Arc::new(CommandChecker::new(
                    arms,
                    &rule.title,
                    bundled,
                    Absent::new(comp.cel().natives(), BTreeSet::new()),
                )))
            }
            None => None,
        };
        let kinds = Kinds::of(default, languages, command);
        if kinds.cels.all().next().is_none() && kinds.command.is_none() {
            return Ok(None);
        }
        let mut meta = checker_manifest(rule)
            .ok_or_else(|| Error::invalid(id, "the rule has no severity or check"))?;
        for check in rule.checks() {
            for capability in &check.requires {
                if !meta.capabilities.contains(capability) {
                    meta.capabilities.push(*capability);
                }
            }
        }
        let mut libraries = BTreeMap::new();
        for cel in kinds.cels.all() {
            libraries.extend(cel.libraries().clone());
        }
        let mut macro_source = serde_json::to_string(&rule.check).unwrap_or_default();
        for spec in rule.languages.values() {
            if let Some(check) = &spec.check {
                macro_source.push_str(&serde_json::to_string(check).unwrap_or_default());
            }
        }
        for fix in rule.fixes() {
            for edits in fix.kind.block().sources() {
                macro_source.push_str(edits);
                if let Ok(program) = comp.cel().compile_shared(edits) {
                    libraries.extend(library::libraries_called(comp, [&**program.as_ref()]));
                }
            }
        }
        library::with_macros(comp, &macro_source, &mut libraries);
        let digest = digest(rule, &libraries)
            .map_err(|e| Error::invalid(id, format!("the rule cannot be hashed: {e}")))?;
        // The findings of a rule are a node of the graph. Those of a rule that
        // reads the directives, which depend on what every other rule found,
        // are made again every run, and so are those of a command that keeps a
        // secret in its environment.
        meta.tools = kinds.command.as_ref().map_or_else(Vec::new, |c| c.tools());
        let uncached = kinds.cels.all().any(|rule| rule.after_suppression())
            || kinds
                .command
                .as_ref()
                .is_some_and(|command| command.has_env());
        meta.digest = (!uncached).then_some(digest);
        Ok(Some(Self {
            meta,
            rule: rule.clone(),
            kinds: Arc::new(kinds),
            libraries,
        }))
    }

    /// What the CEL blocks that select a kind `selected` accepts read, and the
    /// kind of the first of them.
    pub(crate) fn read_where(
        &self,
        selected: impl Fn(SubjectKind) -> bool,
    ) -> Option<(SubjectKind, Reads)> {
        let mut found: Option<(SubjectKind, Reads)> = None;
        for (kind, reads) in self.kinds.cels.all().map(|rule| rule.reads()) {
            if !selected(kind) {
                continue;
            }
            match &mut found {
                Some((_, all)) => all.merge(&reads),
                None => found = Some((kind, reads)),
            }
        }
        found
    }

    /// The id and version of each CEL library the check's expressions call.
    pub(crate) fn libraries(&self) -> BTreeMap<String, String> {
        self.libraries.clone()
    }

    /// The findings of the CEL block over a file: one run, or one for each
    /// language of the code in it, under that language's block and params.
    /// Over the project, the rule's own block. A block that reads the
    /// directives runs once they are known, and the others before.
    fn cel(&self, ctx: &Context, configured: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let Some((file, _)) = ctx.file.filter(|_| self.meta.scope == RunScope::File) else {
            return match &self.kinds.cels.default {
                Some(rule) => rule.check(&self.meta, ctx, &self.resolved(configured, ctx)?, None),
                None => Ok(Vec::new()),
            };
        };
        let late = judges_directives(ctx);
        let languages = self.languages(ctx);
        if languages.is_empty() {
            let Some(rule) = self
                .kinds
                .cels
                .of(file.analysis_language())
                .filter(|rule| rule.after_suppression() == late)
            else {
                return Ok(Vec::new());
            };
            return rule.check(&self.meta, ctx, &self.resolved(configured, ctx)?, None);
        }
        let mut found = Vec::new();
        for language in &languages {
            let Some(rule) = self
                .kinds
                .cels
                .of(language)
                .filter(|rule| rule.after_suppression() == late)
            else {
                continue;
            };
            let params = rule_params(&self.rule, configured, Some(language))?;
            found.extend(rule.check(&self.meta, ctx, &params, Some(language))?);
        }
        Ok(found)
    }

    /// The params of the focused file's language over the rule's defaults.
    fn resolved(
        &self,
        configured: &Params,
        ctx: &Context,
    ) -> Result<Map<String, Value>, PluginError> {
        let language = ctx.file.map(|(file, _)| file.analysis_language());
        rule_params(&self.rule, configured, language)
    }

    /// The languages of the code in the focused file when it is in several, as
    /// a Markdown file with Go and Rust fences is: each is judged under the
    /// params of its own language. Empty when it is in one.
    fn languages(&self, ctx: &Context) -> Vec<String> {
        let Some((file, _)) = ctx.file else {
            return Vec::new();
        };
        let mut languages: BTreeSet<&str> = BTreeSet::from([file.analysis_language()]);
        languages.extend(
            ctx.model
                .symbols_in(&file.path)
                .filter_map(|symbol| ctx.model.language_of(symbol)),
        );
        if languages.len() < 2 {
            return Vec::new();
        }
        languages.into_iter().map(str::to_owned).collect()
    }
}

impl Checker for RuleChecker {
    /// The metadata of the rule the rule was built from.
    fn manifest(&self) -> &CheckerManifest {
        &self.meta
    }

    fn reviews(&self) -> bool {
        self.kinds.cels.all().any(|rule| rule.reviews())
    }

    fn after_suppression(&self) -> bool {
        self.kinds.cels.all().any(|rule| rule.after_suppression())
    }

    fn before_suppression(&self) -> bool {
        self.kinds.command.is_some()
            || self.kinds.cels.all().next().is_none()
            || self.kinds.cels.all().any(|rule| !rule.after_suppression())
    }

    fn requirements_in(&self, language: &str) -> Cow<'_, Requirements> {
        Cow::Owned(self.rule.check_requirements(Some(language), None))
    }

    fn batches(&self) -> bool {
        self.kinds
            .command
            .as_ref()
            .is_some_and(|rule| rule.batched(self.meta.scope))
    }

    fn reads_project(&self) -> bool {
        self.kinds
            .command
            .as_ref()
            .is_some_and(|rule| !rule.cacheable(self.meta.scope))
    }

    fn program_reads(&self) -> Vec<Vec<String>> {
        let command = self.kinds.command.as_ref();
        command.map_or_else(Vec::new, |command| command.reads())
    }

    fn reads(&self) -> Option<(&'static str, Reads)> {
        let (kind, reads) = self.read_where(SubjectKind::is_symbol)?;
        Some((kind.name(), reads))
    }

    fn attributes(&self) -> Vec<String> {
        self.rule.attribute_use().closure().to_vec()
    }

    fn reads_documents(&self) -> Vec<String> {
        let mut documents: Vec<String> = self
            .kinds
            .cels
            .all()
            .flat_map(|rule| rule.reads_documents())
            .collect();
        documents.sort();
        documents.dedup();
        documents
    }

    fn batch(
        &self,
        ctx: &Context,
        params: &Params,
        files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, PluginError> {
        match &self.kinds.command {
            Some(rule) => rule.batch(&self.meta, ctx, &self.resolved(params, ctx)?, files),
            None => Ok(BTreeMap::new()),
        }
    }

    /// Accepts the params when they resolve against the rule's declared
    /// params: known keys of the declared types.
    fn validate(&self, params: &Params) -> Result<(), PluginError> {
        validate_params(&self.rule, params)
    }

    /// Runs once per file or once over the project, following the rule's scope.
    fn check(&self, ctx: &Context, params: &Params) -> Result<Vec<Diagnostic>, PluginError> {
        let mut found = match &self.kinds.command {
            Some(rule) if !judges_directives(ctx) => rule.check(&self.meta, ctx, &|language| {
                rule_params(&self.rule, params, language)
            })?,
            _ => Vec::new(),
        };
        // What the model is asked is read only by a rule that has CEL to run.
        if self.kinds.cels.all().next().is_some() {
            found.extend(self.cel(ctx, params)?);
        }
        Ok(found)
    }
}

impl Kinds {
    /// The blocks of a rule as one: they read the attributes of the graph under
    /// one class, the class of what they read together, which is what the
    /// rule registers.
    fn of(
        default: Option<CelChecker>,
        languages: BTreeMap<String, Option<CelChecker>>,
        command: Option<Arc<CommandChecker>>,
    ) -> Self {
        let mut all: Option<Reads> = None;
        for (_, reads) in default
            .iter()
            .chain(languages.values().filter_map(Option::as_ref))
            .map(CelChecker::reads)
            .filter(|(kind, _)| kind.is_symbol())
        {
            match &mut all {
                Some(all) => all.merge(&reads),
                None => all = Some(reads),
            }
        }
        let class = all.as_ref().map(class_of);
        let shared = |block: CelChecker| Arc::new(block.classed(class.as_deref()));
        Self {
            cels: ByLanguage {
                default: default.map(shared),
                languages: languages
                    .into_iter()
                    .map(|(language, block)| (language, block.map(shared)))
                    .collect(),
            },
            command,
        }
    }
}

/// What the findings of `rule` depend on besides the code: the way it
/// judges (check, scope, severity, params, language values) and the ids and
/// versions of the CEL libraries its expressions call.
pub(crate) fn digest(
    rule: &spec::Rule,
    libraries: &BTreeMap<String, String>,
) -> Result<String, serde_json::Error> {
    let base = (
        libraries,
        rule.uid(),
        &rule.check,
        &rule.scope,
        rule.severity,
        &rule.params,
        &rule.languages,
    );
    match rule.attribute_use().revision() {
        None => serde_json::to_vec(&base),
        Some(attributes) => serde_json::to_vec(&(base, attributes)),
    }
    .map(hash::sha256)
}

/// The CEL block `check` of `rule` runs as: its own, or the one a model check
/// stands on; `None` for a command, and for a model check nothing here runs
/// (the subjects of the others stay with agent review).
fn cel_checker(
    comp: &Composition,
    rule: &spec::Rule,
    check: &spec::Check,
    block: &str,
) -> Result<Option<CelChecker>, Error> {
    let kind = check.kind.block();
    let Some(cel) = kind.as_cel(rule.scope.subject) else {
        return Ok(None);
    };
    // The subjects of a model check that a file does not hold stay with agent
    // review.
    if !kind.deterministic()
        && (checker_manifest(rule).is_none()
            || cel.selects(rule.scope.subject).map(SubjectKind::scope) != Some(RunScope::File))
    {
        return Ok(None);
    }
    Ok(Some(CelChecker::new(comp, rule, &cel, block)?))
}

/// Whether the engine runs the rule now over the directives of the focused
/// file, which it has judged: the blocks that read them run, and no other.
fn judges_directives(ctx: &Context) -> bool {
    ctx.file
        .is_some_and(|(file, _)| ctx.directives.of(&file.path).is_some())
}
