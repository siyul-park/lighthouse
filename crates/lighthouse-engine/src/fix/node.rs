//! Fixes as queries: `fix(rule, finding)` is the edits of one finding, or of
//! one file when the fix reads nothing of a finding, lowered
//! to text and held to the scope of its fix. What the fixer reads of the code
//! model, of the indexes and of the text of the file is recorded as the
//! dependencies of the node, so a round whose edits moved none of them
//! proposes nothing again, and an undo finds its nodes as they were. A fix by
//! a command that reads the file on stdin and prints its new text is the same
//! node, keyed on the program as well: it is run again when the text of the
//! file or the program moves, and a query that starts a program says so, as
//! the check of a command does.
//!
//! What the node is asked is its key: the finding with the attributes it was
//! judged with, or the file alone, with the params, and for a command the program. How the fix of
//! the rule is made is the input `fixing`, set by the host each round: it
//! moves exactly the nodes of the rule.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::Arc,
};

use lighthouse_graph::{Error, Graph, Input, Query, VERSION};
use lighthouse_model::{
    Diagnostic, Params, Safety,
    ucm::{Capability, CodeModel, EditOp, FixOutcome, Held, SymbolId, View},
};
use lighthouse_plugin::{FixRequest, FixRule, Runtime, ValuesRequest};
use lighthouse_protocol::hash;
use lighthouse_spec::{FixScope, Program};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    edits::{TextEdit, apply, keeps_declarations, self_overlap},
    lower::{Lowerer, Sources},
    model::choose_extent,
    program::{self, Launch, NO_ATTRIBUTES},
    rewrite::{Base, Bounds, Change, Changes, accept},
};

/// Why a fix whose operations edit nothing is not proposed.
pub(super) const NO_CHANGE: &str = "the fix changes nothing";

/// How the fix of a rule is made. Set by the host for each rule with a fix of
/// its own. `Stable`.
pub(super) static FIXING: Input<String, Fixing> = Input::new("fixing");

/// The fix of a finding or of a file, by the rule and what is asked as
/// [`Ask`] states it in JSON.
pub(super) static FIX: Query<(String, String), Fixed> =
    Query::new("fix", fix).starting_program(runs_program);

/// What the fixes of a rule share on one file, as its fixer builds it, by the
/// rule and the file with the params it ran with as [`Where`] states them in
/// JSON: built once, whatever the findings, and pulled by the node of each.
/// `Null` when the fixer shares nothing.
pub(super) static VALUES: Query<(String, String), Value> = Query::new("values", values).transient();

/// The file the values of a rule are of, and the params the rule ran with.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Where {
    pub(super) file: PathBuf,
    pub(super) params: Params,
}

impl Where {
    /// The key of the node that answers this for the rule `rule`.
    pub(super) fn key(&self, rule: &str) -> (String, String) {
        (
            rule.to_owned(),
            serde_json::to_string(self).unwrap_or_default(),
        )
    }
}

/// The text edits of operations, and the digest of each file they are in as
/// they were made over it.
struct Lowered {
    edits: Vec<TextEdit>,
    bases: BTreeMap<PathBuf, String>,
    /// The declarations a reorder could not bring where its order wants them.
    left: BTreeMap<SymbolId, String>,
}

/// How the fix of one rule is made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Fixing {
    /// The registered fixer that proposes; empty for a command, which the
    /// asks carry the program of.
    pub(super) fixer: String,
    pub(super) scope: FixScope,
    /// What a command fix does, in the words of the rule's title.
    pub(super) description: String,
    pub(super) requirement: String,
    pub(super) context: String,
    /// What the fix depends on besides the code: the plugins, the languages
    /// as configured and the rule as the catalog has it.
    pub(super) revision: String,
}

/// What a fix is asked for.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Ask {
    pub(super) subject: Subject,
    /// The params the rule ran with.
    pub(super) params: Params,
    /// The program of a fix by a command, for the language of the file.
    pub(super) program: Option<Program>,
    /// The declarations of the file a finding of the rule about which is
    /// hidden, sorted: a reorder leaves them where they are.
    pub(super) held: Vec<SymbolId>,
}

/// What is to be fixed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) enum Subject {
    /// A finding as the check judged it, with what the analysis knew about its
    /// subject.
    Finding {
        finding: Box<Diagnostic>,
        attributes: Value,
    },
    /// Every finding a rule has in a file, for a fix that reads none of them.
    File { rule: String, file: PathBuf },
}

impl Subject {
    pub(super) fn rule(&self) -> &str {
        match self {
            Self::Finding { finding, .. } => &finding.rule_id,
            Self::File { rule, .. } => rule,
        }
    }

    fn file(&self) -> &Path {
        match self {
            Self::Finding { finding, .. } => &finding.file,
            Self::File { file, .. } => file,
        }
    }

    fn finding(&self) -> Option<&Diagnostic> {
        match self {
            Self::Finding { finding, .. } => Some(finding),
            Self::File { .. } => None,
        }
    }
}

impl Ask {
    /// The key of the node that answers this.
    pub(super) fn key(&self) -> (String, String) {
        (
            self.subject.rule().to_owned(),
            serde_json::to_string(self).unwrap_or_default(),
        )
    }
}

/// What a fix came to: the edits of the finding, else why it has none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Fixed {
    Declined(String),
    Made(Made),
}

/// The edits of a fix, as lowered, and what it says of itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Made {
    pub(super) description: String,
    /// The safety the fixer claims, before the project's word.
    pub(super) safety: Safety,
    /// Shared by the proposals of every finding the node answers for.
    pub(super) edits: Arc<Vec<TextEdit>>,
    /// The digest of each file the edits are in, as the fix was made over it.
    pub(super) bases: BTreeMap<PathBuf, String>,
    /// The edits come from operations that only move declarations.
    pub(super) moves_only: bool,
    /// The declarations the fix leaves where they are against its order, and
    /// why: a finding about one is not fixed by it.
    pub(super) left: BTreeMap<SymbolId, String>,
}

/// The project as the node reads it, for the scope of a fix.
struct NodeBase<'a> {
    view: &'a dyn CodeModel,
    sources: &'a Sources<'a>,
}

impl Base for NodeBase<'_> {
    fn project(&self) -> &dyn CodeModel {
        self.view
    }

    fn text(&self, path: &Path) -> Option<String> {
        self.sources.text(path).ok().map(|text| text.to_string())
    }
}

/// Whether the node runs a program.
fn runs_program(_: &Graph, (_, ask): &(String, String)) -> bool {
    serde_json::from_str::<Ask>(ask).is_ok_and(|ask| ask.program.is_some())
}

fn values(graph: &Graph, (rule, at): &(String, String)) -> Result<Value, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let fixing = graph
        .input(&FIXING, rule)?
        .ok_or_else(|| Error::Encode(format!("{rule}: the fix is not declared")))?;
    let at: Where = serde_json::from_str(at)
        .map_err(|e| Error::Encode(format!("{rule}: the file cannot be read: {e}")))?;
    let runtime = Runtime::of(graph)?;
    let Some(fixer) = runtime.registry().fixer(&fixing.fixer) else {
        return Ok(Value::Null);
    };
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let sources = Sources::graph(&runtime.workspace().root, &view, graph);
    let text = sources.text(&at.file).map_err(Error::Encode)?;
    let queries = lighthouse_plugin::queries(graph).map_err(|e| Error::Encode(format!("{e}")))?;
    let made = fixer.values(&ValuesRequest {
        file: &at.file,
        params: &at.params,
        project: &view,
        queries: &queries,
        workspace: runtime.workspace(),
        text: &text,
    });
    if let Some(error) = view.failure() {
        return Err(error);
    }
    made.map_err(|e| Error::Encode(format!("{rule}: the fixer failed: {e}")))
}

fn fix(graph: &Graph, (rule, ask): &(String, String)) -> Result<Fixed, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let fixing = graph
        .input(&FIXING, rule)?
        .ok_or_else(|| Error::Encode(format!("{rule}: the fix is not declared")))?;
    let ask: Ask = serde_json::from_str(ask)
        .map_err(|e| Error::Encode(format!("{rule}: the finding cannot be read: {e}")))?;
    let runtime = Runtime::of(graph)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let sources = Sources::graph(&runtime.workspace().root, &view, graph);
    let made = match &ask.program {
        Some(_) => commanded(&ask, &fixing, (runtime, &view as &dyn CodeModel, &sources)),
        None => proposed(
            graph,
            &ask,
            &fixing,
            (runtime, &view as &dyn CodeModel, &sources),
        ),
    };
    if let Some(error) = view.failure() {
        return Err(error);
    }
    Ok(match made {
        Ok(made) => Fixed::Made(made),
        Err(reason) => Fixed::Declined(reason),
    })
}

/// The fix a registered fixer proposes, lowered.
fn proposed(
    graph: &Graph,
    ask: &Ask,
    fixing: &Fixing,
    (runtime, view, sources): (&Runtime, &dyn CodeModel, &Sources),
) -> Result<Made, String> {
    let (rule_id, file) = (ask.subject.rule(), ask.subject.file());
    let fixer = runtime
        .registry()
        .fixer(&fixing.fixer)
        .ok_or_else(|| format!("fixer `{}` is not registered", fixing.fixer))?;
    let text = sources.text(file)?;
    let rule = FixRule {
        id: rule_id.to_owned(),
        requirement: fixing.requirement.clone(),
        context: fixing.context.clone(),
    };
    let queries = lighthouse_plugin::queries(graph).map_err(|e| format!("{e}"))?;
    let shared = graph
        .query(
            &VALUES,
            &Where {
                file: file.to_owned(),
                params: ask.params.clone(),
            }
            .key(rule_id),
        )
        .map_err(|e| format!("{e}"))?;
    let request = FixRequest {
        file,
        finding: ask.subject.finding(),
        attributes: match &ask.subject {
            Subject::Finding { attributes, .. } => attributes,
            Subject::File { .. } => &Value::Null,
        },
        rule: &rule,
        params: &ask.params,
        project: view,
        queries: &queries,
        workspace: runtime.workspace(),
        text: &text,
        values: &shared,
    };
    match fixer
        .fix(&request)
        .map_err(|e| format!("the fixer failed: {e}"))?
    {
        FixOutcome::Declined { reason } => Err(reason),
        FixOutcome::Proposed {
            description,
            ops,
            safety,
        } => {
            let Lowered { edits, bases, left } = lowered(&ops, &ask.held, runtime, view, sources)?;
            if !edits.is_empty() {
                within(fixing.scope, &ask.subject, &edits, (view, sources))?;
            }
            Ok(Made {
                description,
                safety,
                edits: edits.into(),
                bases,
                moves_only: moves_only(&ops),
                left,
            })
        }
    }
}

/// The fix of a program that prints the new text of the file.
fn commanded(
    ask: &Ask,
    fixing: &Fixing,
    (runtime, view, sources): (&Runtime, &dyn CodeModel, &Sources),
) -> Result<Made, String> {
    let (Some(finding), Some(program)) = (ask.subject.finding(), &ask.program) else {
        return Err("the fix has no program".to_owned());
    };
    let text = sources.text(&finding.file)?;
    let launch = Launch {
        program,
        finding,
        text: text.as_str(),
        params: &ask.params,
        attributes: view
            .file(&finding.file)
            .map_or(&NO_ATTRIBUTES, |f| &f.attributes),
    };
    let changes = program::filter(&launch, runtime.workspace()).map_err(|(_, why)| why)?;
    let extents = if fixing.scope == FixScope::Symbol {
        vec![choose_extent(view, finding, text.as_str())?]
    } else {
        Vec::new()
    };
    let bounds = Bounds {
        who: "the command",
        scope: fixing.scope,
        file: &finding.file,
        extents: &extents,
    };
    let base = NodeBase { view, sources };
    let after = accept(changes, &bounds, &base).map_err(|(_, why)| why)?;
    let (edits, bases) = program::edits_of(&after, &base).map_err(|(_, why)| why)?;
    Ok(Made {
        description: fixing.description.clone(),
        safety: Safety::Safe,
        edits: edits.into(),
        bases,
        moves_only: false,
        left: BTreeMap::new(),
    })
}

/// Whether the edits of a fix stay within its scope, else why they do not:
/// the same check as for the files a command or an agent changed.
fn within(
    scope: FixScope,
    subject: &Subject,
    edits: &[TextEdit],
    (view, sources): (&dyn CodeModel, &Sources),
) -> Result<(), String> {
    if scope == FixScope::Files {
        return Ok(());
    }
    let mut changes = Changes::new();
    for file in edits.iter().map(|e| &e.file).collect::<BTreeSet<_>>() {
        let old = sources.text(file)?;
        let of_file: Vec<&TextEdit> = edits.iter().filter(|e| &e.file == file).collect();
        changes.insert(file.clone(), Change::Text(apply(&old, &of_file)?));
    }
    let extents = match subject.finding() {
        Some(finding) if scope == FixScope::Symbol => vec![choose_extent(
            view,
            finding,
            sources.text(&finding.file)?.as_str(),
        )?],
        _ => Vec::new(),
    };
    let bounds = Bounds {
        who: "the fix",
        scope,
        file: subject.file(),
        extents: &extents,
    };
    accept(changes, &bounds, &NodeBase { view, sources })
        .map(|_| ())
        .map_err(|(_, why)| why)
}

/// The text edits of `ops`, lowered over `view`.
fn lowered(
    ops: &[EditOp],
    held: &[SymbolId],
    runtime: &Runtime,
    view: &dyn CodeModel,
    sources: &Sources,
) -> Result<Lowered, String> {
    let complete = |language: &str| provides(runtime, language, Capability::CompleteReferences);
    let lowerer = Lowerer::new(view, sources, &complete).holding(held);
    let mut edits = Vec::new();
    for op in ops {
        edits.extend(
            lowerer
                .lower(op)
                .map_err(|why| format!("{}: {why}", op_name(op)))?,
        );
    }
    let left = lowerer.into_left();
    if edits.is_empty() && left.is_empty() {
        return Err(NO_CHANGE.to_owned());
    }
    if self_overlap(&edits) {
        return Err("the edits of the fix overlap each other".to_owned());
    }
    if moves_only(ops) {
        for file in edits.iter().map(|e| &e.file).collect::<BTreeSet<_>>() {
            let of_file: Vec<&TextEdit> = edits.iter().filter(|e| &e.file == file).collect();
            keeps_declarations(&sources.text(file)?, &of_file)?;
        }
    }
    let mut bases = BTreeMap::new();
    for edit in &edits {
        if !bases.contains_key(&edit.file) {
            bases.insert(
                edit.file.clone(),
                hash::sha256(sources.text(&edit.file)?.as_str()),
            );
        }
    }
    Ok(Lowered { edits, bases, left })
}

/// Whether the provider of `language` declares `capability`.
fn provides(runtime: &Runtime, language: &str, capability: Capability) -> bool {
    runtime
        .registry()
        .languages()
        .iter()
        .map(|l| l.provider.as_ref())
        .find(|provider| provider.manifest().id == language)
        .is_some_and(|provider| provider.manifest().capabilities.contains(&capability))
}

/// Whether `ops` only move declarations.
fn moves_only(ops: &[EditOp]) -> bool {
    ops.iter()
        .all(|op| matches!(op, EditOp::Move { .. } | EditOp::Reorder { .. }))
}

fn op_name(op: &EditOp) -> &'static str {
    match op {
        EditOp::Move { .. } => "move",
        EditOp::Delete { .. } => "delete",
        EditOp::Reorder { .. } => "reorder",
        EditOp::Rename { .. } => "rename",
        EditOp::DeleteRange { .. } => "delete_range",
        EditOp::Replace { .. } => "replace",
    }
}
