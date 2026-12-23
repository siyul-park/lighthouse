//! A `cel` check: a `where` expression that is true for a violation of the
//! selected values, a message and evidence.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
    time::Instant,
};

use lighthouse_model::{
    Diagnostic, Position, Span,
    ucm::{File, Node, Reference, Symbol, SymbolId},
};
use lighthouse_plugin::{Context, Error as PluginError, Queries, Reads, RuleManifest};
use lighthouse_spec::{AttributeRef, CelCheck, Env, Rule, Select, SharedProgram};
use serde_json::{Map, Value};

use crate::{
    Composition, Error,
    abstain::{Abstain, Candidate},
    attribute::{self, Values},
    base,
    builder::Builder,
    eval::{Frame, Template, Var, cel_var, compile, compile_all},
    glob::slashed,
    indexes::Queried,
    library::{self, FileScope, NodeScope, Role, Variables},
    metrics::MEASURES,
    modules::{self, Declared},
    native::{
        COMMENT, NATIVE, Natives, Subject, attribute_key, class_for, class_of, sort_of, subject_key,
    },
    views::Request,
};

/// Where a finding goes, and what it is about.
#[derive(Clone)]
struct Anchor {
    file: std::path::PathBuf,
    span: Span,
    symbol: Option<SymbolId>,
}

impl CelRule {
    /// Compiles `check` for `rule`. The rule's scope has been checked
    /// against what the check selects when the catalog was validated.
    ///
    /// `block` is the language whose block it is, `""` for the rule's own:
    /// the attributes it reads are the ones that block reads.
    pub(crate) fn new(
        comp: &Composition,
        rule: &Rule,
        check: &CelCheck,
        block: &str,
    ) -> Result<Self, Error> {
        let uses = rule.attribute_use().in_block(block);
        let cel = comp.cel();
        let id = rule.id();
        let select = check
            .selects(rule.scope.subject)
            .ok_or_else(|| Error::invalid(id, "a project rule needs a `select`"))?;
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
        let abstain = Abstain::new(cel, rule, check, (select, uses), block)?;
        let expressions = check
            .expressions()
            .map(|(what, source)| compile(cel, id, &what, source))
            .collect::<Result<Vec<_>, Error>>()?;
        let roots = expressions
            .iter()
            .map(Arc::as_ref)
            .chain(message.programs())
            .collect::<Vec<&SharedProgram>>();
        let variables = library::variables(
            comp,
            id,
            &check.variables,
            &roots,
            Role::Check,
            uses.fields(),
        )?;
        let needs = &variables.needs;
        if needs.reads_file_directives() && select != Select::Directive {
            return Err(Error::invalid(
                id,
                "`request.file.directives` is only available with `select: directive`",
            ));
        }
        let kind = (select == Select::Reference && abstain.is_none())
            .then(|| library::leading_equality(&condition, "object", "kind"))
            .flatten();
        Ok(Self {
            attributes: uses.refs().to_vec(),
            select,
            kind,
            class: class_of(&needs.reads()),
            abstain,
            variables,
            condition,
            message,
            evidence,
            at,
            identity,
        })
    }

    /// The block reading the attributes of the graph under `class`, the class of
    /// what every block of its rule reads together.
    pub(crate) fn classed(mut self, class: Option<&str>) -> Self {
        if let Some(class) = class {
            class.clone_into(&mut self.class);
        }
        self
    }

    /// The id and version of each library the expressions call: part of what
    /// a stored finding depends on.
    pub(crate) fn libraries(&self) -> &BTreeMap<String, String> {
        &self.variables.libraries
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

    /// The sort of subject whose attributes the expressions read, and which fields.
    pub(crate) fn reads(&self) -> Option<(&'static str, Reads)> {
        Some((sort_of(self.select)?, self.variables.needs.reads()))
    }

    /// The fields of a document that the engine works out which the
    /// expressions read: only a check that selects rules reads documents.
    pub(crate) fn reads_documents(&self) -> Vec<String> {
        if self.select != Select::Rule {
            return Vec::new();
        }
        base::COMPUTED_RULE_ATTRIBUTES
            .iter()
            .filter(|field| self.variables.needs.field(field))
            .map(|field| (*field).to_owned())
            .collect()
    }

    /// The analyzers whose attributes the expressions read.
    pub(crate) fn analyzers(&self) -> Vec<String> {
        if self.variables.needs.field("metrics") {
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
        let attributes = self.attribute_values(ctx)?;
        let indexes = Queried::new(ctx.queries);
        let builder = Builder::new(ctx, &indexes, &self.variables.needs)?
            .with_attributes(&self.attributes, ctx.queries);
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
            skipped: RefCell::default(),
            shared: FileScope::new(
                &self.variables,
                cel_var(&Value::Object(options.clone())),
                Request::new(
                    &meta.id,
                    meta.severity.as_str(),
                    ctx.file
                        .map(|(file, _)| focus.unwrap_or_else(|| file.analysis_language()))
                        .unwrap_or_default(),
                ),
                self.variables
                    .held(meta.scope == lighthouse_model::RunScope::File),
            ),
        };
        // The attributes were pulled above, each under its own deadline.
        let started = Instant::now();
        let found = match meta.scope {
            lighthouse_model::RunScope::File => run.check_file(ctx),
            lighthouse_model::RunScope::Project => run.check_project(ctx),
        };
        if let Some(error) = run.builder.failure() {
            return Err(error);
        }
        let mut found = found?;
        if started.elapsed() > ctx.deadline {
            let over = ctx.file.map_or_else(
                || "the project".to_owned(),
                |(file, _)| format!("`{}`", slashed(&file.path)),
            );
            return Err(PluginError::Incomplete(format!(
                "{over}: it took more than {}s",
                ctx.deadline.as_secs_f64()
            )));
        }
        run.tell_skipped(ctx);
        if let Some(abstain) = self.abstain.as_ref().filter(|_| reviewing) {
            found.extend(abstain.settle(ctx, run.candidates.take()));
        }
        Ok(found)
    }

    /// The values of the attributes the rule reads in the focused file: the
    /// ones a node has not, for its language has none, are left out of it.
    fn attribute_values(&self, ctx: &Context) -> Result<Values, PluginError> {
        let Some((file, _)) = ctx.file.filter(|_| !self.attributes.is_empty()) else {
            return Ok(Vec::new());
        };
        attribute::read(ctx.queries, &self.attributes, &file.path)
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
    shared: FileScope<'a>,
    /// The attributes that subjects the rule did not apply to have not.
    skipped: RefCell<BTreeSet<String>>,
}

/// A CEL check with every expression compiled.
pub(crate) struct CelRule {
    /// The attributes the expressions read.
    attributes: Vec<AttributeRef>,
    select: Select,
    variables: Variables,
    condition: Arc<SharedProgram>,
    message: Template,
    evidence: Vec<(String, Arc<SharedProgram>)>,
    at: Option<At>,
    identity: Option<Identity>,
    abstain: Option<Abstain>,
    /// The kind of reference the rule judges, when its `where` leads with
    /// `object.kind == '<kind>'` and no model abstains on the others: the other
    /// references are not subjects, so none is built.
    kind: Option<String>,
    /// The class of what the expressions read of the selected value.
    class: String,
}

struct Identity {
    subject: Arc<SharedProgram>,
    snippet: Option<Arc<SharedProgram>>,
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
    symbol: Option<Arc<SharedProgram>>,
    line: Option<Arc<SharedProgram>>,
    end_line: Option<Arc<SharedProgram>>,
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

mod evaluation;
#[cfg(test)]
mod fidelity;

/// Where the findings about `reference` of `file` are reported, when it
/// starts at a subject of the rule's scope: at the identifier that names the
/// target, held by the symbol that holds the reference. A reference of a module
/// is judged by the file it stands in.
fn reference_anchor(ctx: &Context, file: &File, reference: &Reference) -> Option<Anchor> {
    let project = ctx.model;
    let admitted = match &reference.from {
        Node::Symbol(id) => project
            .symbol(id)
            .is_some_and(|s| ctx.applies.admits_symbol(project, s)),
        Node::Module(m) => project
            .module(m)
            .is_none_or(|module| ctx.applies.admits_module(module, &[file])),
    };
    admitted.then(|| Anchor {
        file: file.path.clone(),
        span: reference.span,
        symbol: match &reference.from {
            Node::Symbol(id) => Some(id.clone()),
            Node::Module(_) => None,
        },
    })
}

/// Whether a module is a subject of the rule, by the files that declare it.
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
) -> Result<Option<Arc<SharedProgram>>, Error> {
    source
        .as_deref()
        .map(|source| compile(cel, id, what, source))
        .transpose()
}
