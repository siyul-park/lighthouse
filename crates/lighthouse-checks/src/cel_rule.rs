//! A `cel` check: a `where` expression that is true for a violation of the
//! selected values, a message and evidence.

use std::{
    cell::RefCell,
    collections::BTreeMap,
    sync::{Arc, OnceLock},
};

use cel::{
    ExecutionError, Program,
    common::value::{CowVal, Val},
    context::VariableResolver,
};
use lighthouse_model::{
    Diagnostic, Position, Span,
    ucm::{Edge, File, Node, Symbol, SymbolId},
};
use lighthouse_plugin::{Context, Error as PluginError, Queries, Reads, RuleManifest};
use lighthouse_spec::{
    AttributeRef, CelCheck, Decision, Env, OBJECT, PARAMS, REQUEST, Select, VARIABLES,
};
use serde_json::{Map, Value};

use crate::{
    Composition, Error,
    abstain::{Abstain, Candidate},
    attribute::{self, Values},
    builder::Builder,
    eval::{Frame, Template, Var, cel_fact, compile, compile_all, compile_shared},
    fact::{COMMENT, FACT, FUNCTION, Facts, SYMBOL, Subject, TEST, class_of, fact_key},
    facts,
    indexes::Queried,
    library::{self, Needs},
    metrics::MEASURES,
    modules::{self, Declared},
    views::{Fields, Request, View},
};

/// Where a finding goes, and what it is about.
#[derive(Clone)]
struct Anchor {
    file: std::path::PathBuf,
    span: Span,
    symbol: Option<SymbolId>,
}

impl CelRule {
    /// Compiles `check` for `decision`. The decision's scope has been checked
    /// against what the check selects when the catalog was validated.
    pub(crate) fn new(
        comp: &Composition,
        decision: &Decision,
        check: &CelCheck,
    ) -> Result<Self, Error> {
        let cel = comp.cel();
        let id = decision.id();
        let select = check
            .selects(decision.scope.subject)
            .ok_or_else(|| Error::invalid(id, "a project decision needs a `select`"))?;
        let mut library = cel.context();
        let declared = library::declare_variables(cel, id, &mut library, &check.variables)?;
        let (values, bodies) = (declared.values, declared.bodies);
        let variables: Vec<(String, Arc<Program>)> = values
            .into_iter()
            .map(|v| {
                Ok((
                    v.name.clone(),
                    compile_shared(cel, id, &format!("variable `{}`", v.name), &v.expression)?,
                ))
            })
            .collect::<Result<_, Error>>()?;
        let level = file_level(&variables);
        let shared = |name: &str| {
            variables
                .iter()
                .zip(&level)
                .any(|((variable, _), file_level)| *file_level && variable == name)
        };
        library::check_scope(cel, id, &declared.functions, &bodies, &shared)?;
        let condition = compile(cel, id, "where", &check.condition)?;
        let message = Template::compile(cel, id, "message", &check.message)?;
        let evidence = compile_all(cel, id, "evidence", &check.evidence)?;
        let at = check
            .at
            .as_ref()
            .map(|at| At::compile(cel, id, at))
            .transpose()?;
        let identity = check
            .identity
            .as_ref()
            .map(|i| Identity::compile(cel, id, i))
            .transpose()?;
        let abstain = Abstain::new(cel, decision, check, select)?;
        let read = variables
            .iter()
            .map(|(_, program)| program.as_ref())
            .chain(bodies.iter().map(Arc::as_ref))
            .chain([&condition])
            .chain(message.programs())
            .chain(evidence.iter().map(|(_, program)| program))
            .chain(
                at.iter()
                    .flat_map(|at| [&at.symbol, &at.line, &at.end_line].into_iter().flatten()),
            )
            .chain(
                identity
                    .iter()
                    .flat_map(|i| [Some(&i.subject), i.snippet.as_ref()].into_iter().flatten()),
            )
            .chain(abstain.iter().map(Abstain::program))
            .collect::<Vec<&Program>>();
        library::check_calls(
            comp,
            id,
            &library,
            &declared.functions,
            read.iter().copied(),
        )?;
        let names: Vec<&str> = variables.iter().map(|(name, _)| name.as_str()).collect();
        library::check_roots(id, &names, read.iter().copied(), false)?;
        let roots: Vec<&Program> = read[variables.len() + bodies.len()..].to_vec();
        let (used, called) = library::reached(&variables, &declared.functions, &bodies, &roots);
        let needs = Needs::reading_attributed(
            library::read_by(&roots, &variables, &used, &bodies, &called),
            decision.attribute_use().fields().clone(),
        );
        if needs.reads_file_directives() && select != Select::Directive {
            return Err(Error::invalid(
                id,
                "`request.file.directives` is only available with `select: directive`",
            ));
        }
        let libraries = library::libraries_called(comp, read.iter().copied());
        Ok(Self {
            attributes: decision.attribute_use().refs().to_vec(),
            libraries,
            select,
            file_level: level,
            used,
            class: class_of(&needs.reads()),
            needs,
            abstain,
            variables,
            condition,
            message,
            evidence,
            at,
            identity,
            library,
        })
    }

    /// The id and version of each library the expressions call: part of what
    /// a stored finding depends on.
    pub(crate) fn libraries(&self) -> &BTreeMap<String, String> {
        &self.libraries
    }

    /// Whether the check judges the suppression directives, which are known
    /// once the other rules have run.
    pub(crate) fn after_suppression(&self) -> bool {
        self.select == Select::Directive
    }

    /// Whether the check has a route that puts subjects to the models.
    pub(crate) fn reviews(&self) -> bool {
        self.abstain.is_some()
    }

    /// The sort of subject whose facts the expressions read, and which fields.
    pub(crate) fn reads(&self) -> Option<(&'static str, Reads)> {
        let subject = match self.select {
            Select::Symbol => SYMBOL,
            Select::Function => FUNCTION,
            Select::Test => TEST,
            _ => return None,
        };
        Some((subject, self.needs.reads()))
    }

    /// The fields of a document that the engine works out which the
    /// expressions read: only a check that selects decisions reads documents.
    pub(crate) fn reads_documents(&self) -> Vec<String> {
        if self.select != Select::Decision {
            return Vec::new();
        }
        facts::COMPUTED_DOCUMENT_FACTS
            .iter()
            .filter(|field| self.needs.field(field))
            .map(|field| (*field).to_owned())
            .collect()
    }

    /// The analyzers whose facts the expressions read.
    pub(crate) fn analyzers(&self) -> Vec<String> {
        if self.needs.field("metrics") {
            vec![MEASURES.to_owned()]
        } else {
            Vec::new()
        }
    }

    pub(crate) fn check(
        &self,
        meta: &RuleManifest,
        ctx: &Context,
        options: &Map<String, Value>,
        focus: Option<&str>,
    ) -> Result<Vec<Diagnostic>, PluginError> {
        let Some(attributes) = self.attribute_values(ctx, &meta.id)? else {
            return Ok(Vec::new());
        };
        let indexes = Queried::new(ctx.queries);
        let builder = Builder::new(ctx, &indexes, &self.needs)?;
        let reviewing = self.reviews() && ctx.models.asks(&meta.id);
        let run = Evaluation {
            rule: self,
            attributes,
            reviewing,
            meta,
            builder,
            queries: ctx.queries,
            focus,
            candidates: RefCell::default(),
            shared: Shared::new(
                self,
                meta.scope,
                cel_fact(&Value::Object(options.clone())),
                Request::new(
                    &meta.id,
                    meta.severity.as_str(),
                    ctx.file
                        .map(|(file, _)| focus.unwrap_or_else(|| file.analysis_language()))
                        .unwrap_or_default(),
                ),
            ),
        };
        let found = match meta.scope {
            lighthouse_model::RunScope::File => run.check_file(ctx),
            lighthouse_model::RunScope::Project => run.check_project(ctx),
        };
        if let Some(error) = run.builder.failure() {
            return Err(error);
        }
        let mut found = found?;
        if let Some(abstain) = self.abstain.as_ref().filter(|_| reviewing) {
            found.extend(abstain.settle(ctx, meta, run.candidates.take()));
        }
        Ok(found)
    }

    /// The values of the attributes the rule reads in the focused file; none
    /// when one of them has no value for the file's language, where the rule
    /// is not applicable.
    fn attribute_values(&self, ctx: &Context, rule: &str) -> Result<Option<Values>, PluginError> {
        let Some((file, _)) = ctx.file.filter(|_| !self.attributes.is_empty()) else {
            return Ok(Some(Vec::new()));
        };
        let name = file.path.to_string_lossy();
        let mut found = Vec::new();
        for read in &self.attributes {
            let values = attribute::pull(ctx.queries, &read.id, &name)?;
            if let Some(error) = &values.error {
                return Err(PluginError::Incomplete(format!(
                    "{rule}: execution error: {error}"
                )));
            }
            if !values.applicable {
                return Ok(None);
            }
            found.push((read.field.clone(), read.subject, values));
        }
        Ok(Some(found))
    }
}

struct Evaluation<'a> {
    rule: &'a CelRule,
    /// The values of the attributes the rule reads, in the file it judges.
    attributes: Values,
    /// Whether the `abstain` route is evaluated: the run asks the models of this rule.
    reviewing: bool,
    meta: &'a RuleManifest,
    builder: Builder<'a>,
    queries: &'a dyn Queries,
    /// The language a run of a file with code in several is about: its
    /// symbols are the subjects, and the options are the language's. The
    /// subjects that are no symbol belong to the language of the file.
    focus: Option<&'a str>,
    /// The subjects `abstain` picked, to be put to the models.
    candidates: RefCell<Vec<Candidate>>,
    /// What the judgments of the file read in place.
    shared: Shared<'a>,
}

/// A CEL check with every expression compiled.
pub(crate) struct CelRule {
    /// The attributes the expressions read.
    attributes: Vec<AttributeRef>,
    select: Select,
    variables: Vec<(String, Arc<Program>)>,
    condition: Program,
    message: Template,
    evidence: Vec<(String, Program)>,
    at: Option<At>,
    identity: Option<Identity>,
    abstain: Option<Abstain>,
    needs: Needs,
    /// The class of what the expressions read of the selected value.
    class: String,
    /// Per variable: whether it reads nothing of the selected value (only the
    /// file, the options and variables like it), so a file has one value of it.
    file_level: Vec<bool>,
    /// Per variable, whether an expression of the check reads it, directly or
    /// through another: the others are not evaluated.
    used: Vec<bool>,
    library: cel::Context<'static, 'static>,
    /// The libraries (id and version) whose functions the expressions call.
    libraries: BTreeMap<String, String>,
}

struct Identity {
    subject: Program,
    snippet: Option<Program>,
}

impl Identity {
    fn compile(cel: &Env, id: &str, identity: &lighthouse_spec::Identity) -> Result<Self, Error> {
        Ok(Self {
            subject: compile(cel, id, "identity.subject", &identity.subject)?,
            snippet: optional(cel, id, "identity.snippet", &identity.snippet)?,
        })
    }
}

struct At {
    symbol: Option<Program>,
    line: Option<Program>,
    end_line: Option<Program>,
}

impl At {
    fn compile(cel: &Env, id: &str, at: &lighthouse_spec::At) -> Result<Self, Error> {
        let maybe = |what: &str, source: &Option<String>| optional(cel, id, what, source);
        Ok(Self {
            symbol: maybe("at.symbol", &at.symbol)?,
            line: maybe("at.line", &at.line)?,
            end_line: maybe("at.endLine", &at.end_line)?,
        })
    }
}

/// The variables of one judgment, read through one resolver: the selected
/// value, the check's variables that read it, found when first read and never
/// when nothing reads them (a message and its evidence are read only by a
/// subject that is found), and, from the file, what its judgments share.
struct Judged<'a> {
    shared: &'a Shared<'a>,
    /// The selected value, under the name the check gives it.
    value: Subject,
    /// Per variable of the check, its value for this subject; unused by one
    /// that reads nothing of the subject, which the file holds.
    values: Vec<OnceLock<Option<Var>>>,
}

impl<'a> Judged<'a> {
    fn new(shared: &'a Shared<'a>, value: Subject) -> Self {
        Self {
            shared,
            value,
            values: shared
                .rule
                .variables
                .iter()
                .map(|_| OnceLock::new())
                .collect(),
        }
    }

    /// The variable `name`: one that reads the subject is found here, when
    /// first read; the others are the file's.
    fn variable(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        let rule = self.shared.rule;
        let at = rule
            .variables
            .iter()
            .position(|(variable, _)| variable == name)
            .filter(|at| rule.used[*at] && self.shared.names[*at].is_none());
        match at {
            Some(at) => self.values[at]
                .get_or_init(|| self.compute(at))
                .as_ref()
                .map(|fact| fact.as_ref())
                .ok_or_else(|| ExecutionError::undeclared_reference(name)),
            None => self.shared.variable(name),
        }
    }

    /// The value of variable number `at` for the subject, `None` when it
    /// could not be found: `failed` says why.
    fn compute(&self, at: usize) -> Option<Var> {
        let (name, program) = &self.shared.rule.variables[at];
        let mut scope = self.shared.rule.library.new_inner_scope();
        scope.set_variable_resolver(self);
        let value = program
            .execute(&scope)
            .map_err(|e| format!("variable `{name}`: {e}"))
            .and_then(|value| {
                Var::try_from(value)
                    .map_err(|_| format!("variable `{name}`: the value cannot be held"))
            });
        match value {
            Ok(fact) => Some(fact),
            Err(message) => {
                let _ = self.shared.failed.set(message);
                None
            }
        }
    }
}

impl VariableResolver for Judged<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            OBJECT => Some(CowVal::Borrowed(self.value.val())),
            VARIABLES => Some(CowVal::owned(View(JudgedVariables(self)))),
            _ => self.shared.resolve(variable),
        }
    }
}

/// `variables` while a subject is judged.
#[derive(Clone, Copy)]
struct JudgedVariables<'s, 'a>(&'s Judged<'a>);

impl Fields for JudgedVariables<'_, '_> {
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        self.0.variable(name)
    }
}

/// The values of one file that all its judgments read without holding a copy
/// each: the `params`, the `request` (with the file as a value, for
/// expressions that read `request.file` while judging something in it), and
/// the file-level variables, found when first read and never when nothing
/// reads them. A frame sees them through its variable resolver.
struct Shared<'a> {
    rule: &'a CelRule,
    params: Var,
    request: Request,
    /// The name of each variable that is file-level; none when the check runs
    /// over the project, which has no file.
    names: Vec<Option<String>>,
    /// Their values, `None` when one could not be found: `failed` says why.
    values: Vec<OnceLock<Option<Var>>>,
    failed: OnceLock<String>,
}

impl<'a> Shared<'a> {
    fn new(
        rule: &'a CelRule,
        scope: lighthouse_model::RunScope,
        params: Var,
        request: Request,
    ) -> Self {
        let per_file = scope == lighthouse_model::RunScope::File;
        Self {
            rule,
            params,
            request,
            failed: OnceLock::new(),
            names: rule
                .variables
                .iter()
                .zip(&rule.file_level)
                .map(|((name, _), level)| (*level && per_file).then(|| name.clone()))
                .collect(),
            values: rule.variables.iter().map(|_| OnceLock::new()).collect(),
        }
    }

    /// The file-level variable `name`, found when first read.
    fn variable(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        let at = self
            .names
            .iter()
            .position(|variable| variable.as_deref() == Some(name))
            .ok_or_else(|| ExecutionError::no_such_key(name))?;
        self.values[at]
            .get_or_init(|| self.compute(at))
            .as_ref()
            .map(|fact| fact.as_ref())
            .ok_or_else(|| ExecutionError::undeclared_reference(name))
    }

    /// The value of file-level variable number `at`, read through this
    /// resolver as the expressions of a judgment read it.
    fn compute(&self, at: usize) -> Option<Var> {
        let (name, program) = &self.rule.variables[at];
        let mut scope = self.rule.library.new_inner_scope();
        scope.set_variable_resolver(self);
        let value = program
            .execute(&scope)
            .map_err(|e| format!("variable `{name}`: {e}"))
            .and_then(|value| {
                Var::try_from(value)
                    .map_err(|_| format!("variable `{name}`: the value cannot be held"))
            });
        match value {
            Ok(fact) => Some(fact),
            Err(message) => {
                let _ = self.failed.set(message);
                None
            }
        }
    }
}

impl VariableResolver for Shared<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            PARAMS => Some(CowVal::Borrowed(self.params.as_ref())),
            REQUEST => Some(CowVal::Borrowed(&self.request)),
            VARIABLES => Some(CowVal::owned(View(SharedVariables(self)))),
            _ => None,
        }
    }
}

/// `variables` while only what the file holds is read.
#[derive(Clone, Copy)]
struct SharedVariables<'s, 'a>(&'s Shared<'a>);

impl Fields for SharedVariables<'_, '_> {
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        self.0.variable(name)
    }
}

mod evaluation;
#[cfg(test)]
mod fidelity;

/// Per variable, whether it is file-level: it reads no `object` and no
/// variable that does.
pub(crate) fn file_level(variables: &[(String, Arc<Program>)]) -> Vec<bool> {
    let mut per_subject: Vec<&str> = Vec::new();
    variables
        .iter()
        .map(|(name, program)| {
            let level = !reads_subject(program, &per_subject);
            if !level {
                per_subject.push(name);
            }
            level
        })
        .collect()
}

/// Whether `program` reads the `object` or one of the `variables` named.
pub(crate) fn reads_subject(program: &Program, variables: &[&str]) -> bool {
    lighthouse_spec::program_identifiers(program).contains(OBJECT)
        || lighthouse_spec::variable_reads(program)
            .iter()
            .any(|name| variables.contains(&name.as_str()))
}

/// Where the findings about the edge at position `at` are reported, when it
/// starts at a subject of the decision's scope: at the site of the edge when
/// the provider reports it, else at its symbol or the top of its file. A
/// module edge is judged by the file it comes from, so a module that declares
/// no symbol is judged too; an edge of no one file goes to the module's anchor.
fn edge_anchor<'p>(
    ctx: &Context<'p>,
    declared: &BTreeMap<&str, Declared<'p>>,
    at: usize,
    edge: &Edge,
) -> Option<Anchor> {
    let project = ctx.model;
    match &edge.from {
        Node::Symbol(id) => {
            let symbol = project
                .symbol(id)
                .filter(|s| ctx.applies.admits_symbol(project, s))?;
            Some(Anchor {
                file: symbol.file.clone(),
                span: edge
                    .site
                    .unwrap_or_else(|| crate::facts::span_of(project, &symbol.id)),
                symbol: None,
            })
        }
        Node::Module(m) => {
            let module = project.module(m);
            if let Some(origin) = project.origin(at) {
                let files: Vec<&File> = project.file(origin).into_iter().collect();
                return module
                    .is_none_or(|module| ctx.applies.admits_module(module, &files))
                    .then(|| Anchor {
                        file: origin.to_owned(),
                        span: edge.site.unwrap_or_else(top_of_file),
                        symbol: None,
                    });
            }
            let declared = declared.get(m.as_str())?;
            module
                .is_none_or(|module| admits_module(ctx, declared, module))
                .then(|| Anchor {
                    file: declared.anchor.file.clone(),
                    span: edge.site.unwrap_or(declared.anchor_span),
                    symbol: None,
                })
        }
    }
}

/// Whether a module is a subject of the decision, by the files that declare it.
fn admits_module(
    ctx: &Context,
    declared: &Declared,
    module: &lighthouse_model::ucm::Module,
) -> bool {
    let files: Vec<&File> = declared
        .files
        .iter()
        .filter_map(|path| ctx.model.file(path))
        .collect();
    ctx.applies.admits_module(module, &files)
}

/// The start of a file, where findings that belong to a whole file go.
fn top_of_file() -> Span {
    let p = Position { line: 1, col: 1 };
    Span { start: p, end: p }
}

/// `source` compiled, when there is one.
fn optional(
    cel: &Env,
    id: &str,
    what: &str,
    source: &Option<String>,
) -> Result<Option<Program>, Error> {
    source
        .as_deref()
        .map(|source| compile(cel, id, what, source))
        .transpose()
}
