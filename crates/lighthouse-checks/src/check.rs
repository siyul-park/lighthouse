//! The check a rule's `check` block compiles into: a CEL expression over the code
//! model, or a program.
//! The rule supplies id, severity, scope, options and the examples that
//! `lighthouse rule test` runs.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};

use lighthouse_model::{Diagnostic, Options, RunScope};

use lighthouse_plugin::{Context, Error as PluginError, Reads, Rule, RuleManifest};
use lighthouse_protocol::hash;
use lighthouse_spec::{self as spec, CheckKind, Select};
use serde_json::{Map, Value};

use crate::{
    Composition, Error,
    cel_rule::CelRule,
    command::CommandRule,
    library,
    manifest::{rule_manifest, rule_options, validate_options},
};

/// A rule built from a rule and its check.
#[derive(Clone)]
pub(crate) struct Check {
    meta: RuleManifest,
    rule: spec::Rule,
    kind: Arc<Kind>,
    libraries: BTreeMap<String, String>,
}

enum Kind {
    Cel(Box<CelRule>),
    Command(Box<CommandRule>),
}

impl Check {
    /// Compiles the check of `rule`; `None` for a rule whose check no
    /// program runs here (`judged`, `rpc`) or that has none.
    pub(crate) fn new(comp: &Composition, rule: &spec::Rule) -> Result<Option<Self>, Error> {
        let id = rule.id();
        let Some(check) = &rule.check else {
            return Ok(None);
        };
        let kind = match &check.kind {
            CheckKind::Cel(cel) => Kind::Cel(Box::new(CelRule::new(comp, rule, cel)?)),
            CheckKind::Command(command) => Kind::Command(Box::new(CommandRule::new(
                command,
                command.programs(rule),
                &rule.title,
                rule.bundled(
                    comp.bundled()
                        .map_err(|e| Error::invalid(id, e.to_string()))?,
                ),
            )?)),
            CheckKind::Model(model) => {
                // A model check only ranges over subjects of a file; the
                // others stay with agent review.
                let Some(cel) = model.as_cel(rule.scope.subject) else {
                    return Ok(None);
                };
                if rule_manifest(rule).is_none() {
                    return Ok(None);
                }
                if cel.selects(rule.scope.subject).map(Select::scope) != Some(RunScope::File) {
                    return Ok(None);
                }
                Kind::Cel(Box::new(CelRule::new(comp, rule, &cel)?))
            }
        };
        let mut meta = rule_manifest(rule)
            .ok_or_else(|| Error::invalid(id, "the rule has no severity or check"))?;
        if let Kind::Cel(rule) = &kind {
            meta.analyzers = rule.analyzers();
        }
        meta.capabilities.clone_from(&check.requires);
        let mut libraries = match &kind {
            Kind::Cel(rule) => rule.libraries().clone(),
            _ => BTreeMap::new(),
        };
        let check_source = serde_json::to_string(&rule.check).unwrap_or_default();
        let mut macro_source = check_source;
        if let Some(fix) = &rule.fix
            && let lighthouse_spec::FixKind::Cel { edits, .. } = &fix.kind
        {
            macro_source.push_str(edits);
            if let Ok(program) = comp.cel().compile_shared(edits) {
                libraries.extend(library::libraries_called(comp, [program.as_ref()]));
            }
        }
        library::with_macros(comp, &macro_source, &mut libraries);
        let revision = revision(rule, &libraries)
            .map_err(|e| Error::invalid(id, format!("the rule cannot be hashed: {e}")))?;
        // The findings of a program that reads the code model are a node of
        // the graph; those of a command, which reads whatever the program
        // reads, and of a rule that reads the directives, which depend on what
        // every other rule found, are made again every run, unless the command
        // is cacheable: it keeps no secret in its environment and says what its
        // programs read.
        let tools = match &kind {
            Kind::Command(rule) => rule.tools(),
            Kind::Cel(_) => Vec::new(),
        };
        meta.revision = match &kind {
            Kind::Cel(rule) if rule.after_suppression() => None,
            Kind::Command(rule) if !rule.cacheable(meta.scope) => None,
            _ => Some(revision),
        };
        meta.tools = tools;
        Ok(Some(Self {
            meta,
            rule: rule.clone(),
            kind: Arc::new(kind),
            libraries,
        }))
    }

    /// The id and version of each CEL library the check's expressions call.
    pub(crate) fn libraries(&self) -> BTreeMap<String, String> {
        self.libraries.clone()
    }

    /// The findings of a CEL rule over a file: one run, or one for each
    /// language of the code in it, under that language's options.
    fn cel(
        &self,
        rule: &CelRule,
        ctx: &Context,
        configured: &Options,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        let languages = if self.meta.scope == RunScope::File {
            self.languages(ctx)
        } else {
            Vec::new()
        };
        if languages.is_empty() {
            return rule.check(&self.meta, ctx, &self.resolved(configured, ctx)?, None);
        }
        let mut found = Vec::new();
        for language in &languages {
            let options = rule_options(&self.rule, configured, Some(language))?;
            found.extend(rule.check(&self.meta, ctx, &options, Some(language))?);
        }
        Ok(found)
    }

    /// The options of the focused file's language over the rule's defaults.
    fn resolved(
        &self,
        configured: &Options,
        ctx: &Context,
    ) -> Result<Map<String, Value>, PluginError> {
        let language = ctx.file.map(|(file, _)| file.analysis_language());
        rule_options(&self.rule, configured, language)
    }

    /// The languages of the code in the focused file when it is in several, as
    /// a Markdown file with Go and Rust fences is: each is judged under the
    /// options of its own language. Empty when it is in one.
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

impl Rule for Check {
    /// The metadata of the rule the rule was built from.
    fn manifest(&self) -> &RuleManifest {
        &self.meta
    }

    fn reviews(&self) -> bool {
        matches!(&*self.kind, Kind::Cel(rule) if rule.reviews())
    }

    fn after_suppression(&self) -> bool {
        matches!(&*self.kind, Kind::Cel(rule) if rule.after_suppression())
    }

    fn batches(&self) -> bool {
        matches!(&*self.kind, Kind::Command(rule) if rule.batched(self.meta.scope))
    }

    fn reads(&self) -> Option<(&'static str, Reads)> {
        match &*self.kind {
            Kind::Cel(rule) => rule.reads(),
            Kind::Command(_) => None,
        }
    }

    fn attributes(&self) -> Vec<String> {
        self.rule.attribute_use().closure().to_vec()
    }

    fn reads_documents(&self) -> Vec<String> {
        match &*self.kind {
            Kind::Cel(rule) => rule.reads_documents(),
            Kind::Command(_) => Vec::new(),
        }
    }

    fn batch(
        &self,
        ctx: &Context,
        options: &Options,
        files: &[PathBuf],
    ) -> Result<BTreeMap<PathBuf, Vec<Diagnostic>>, PluginError> {
        match &*self.kind {
            Kind::Command(rule) => {
                rule.batch(&self.meta, ctx, &self.resolved(options, ctx)?, files)
            }
            Kind::Cel(_) => Ok(BTreeMap::new()),
        }
    }

    /// Accepts the options when they resolve against the rule's declared
    /// options: known keys of the declared types.
    fn validate(&self, options: &Options) -> Result<(), PluginError> {
        validate_options(&self.rule, options)
    }

    /// Runs once per file or once over the project, following the rule's scope.
    fn check(&self, ctx: &Context, options: &Options) -> Result<Vec<Diagnostic>, PluginError> {
        match self.kind.as_ref() {
            Kind::Cel(rule) => self.cel(rule, ctx, options),
            Kind::Command(rule) => rule.check(&self.meta, ctx, &self.resolved(options, ctx)?),
        }
    }
}

/// What the findings of `rule` depend on besides the code: the way it
/// judges (check, scope, severity, options, language values) and the ids and
/// versions of the CEL libraries its expressions call.
pub(crate) fn revision(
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
