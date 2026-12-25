//! What the flags of the rules of a cell say of the shapes: which shapes
//! no arrangement satisfies, the minimal sets of rules that make them so,
//! and the smallest shape that shows each. The flags are inputs of the graph
//! (a rule's, once, under everything it depends on) and the verdict is a
//! query of them, so a changed rule is the only one run again.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_graph::{Error, Graph, Input, Query};
use serde::{Deserialize, Serialize};

use super::{
    Alphabet, Arrangement, Assumption, Incomplete, Language, Shape, enumerate,
    search::{Search, Table},
};

/// What a rule flags in a scratch project, set once it ran.
pub(crate) static FLAGS: Input<FlagsKey, Flags> = Input::new("witness-flags").persisted();

/// The verdict on a cell, composed of the flags of its rules.
pub(crate) static VERDICT: Query<CellKey, Verdict> = Query::new("witness-verdict", verdict);

/// What a search of a cell found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Verdict {
    /// The minimal sets of two or more rules that cannot hold together,
    /// each with its smallest shape, in the order of their rules.
    pub contradictions: Vec<Contradiction>,
    /// Rules that flag every arrangement of a shape alone: a nogood of
    /// one, which also keeps every set that holds it from being reported.
    pub single: Vec<Single>,
    pub basis: Basis,
}

/// What the verdict rests on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Basis {
    /// No other contradiction exists among the shapes of up to
    /// `declarations`: never "proven consistent".
    Bounded(Bounded),
    /// The search could not be completed; why. The contradictions it found,
    /// if any, stand, and nothing else is said.
    Incomplete(Vec<Incomplete>),
}

/// The scope of a complete search.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bounded {
    pub declarations: usize,
    pub alphabet: String,
    pub renderer: String,
    /// The rules as the search saw them, each with the digest of what it
    /// asks and the params it ran with.
    pub params: Vec<Assumption>,
}

/// A set of rules that cannot hold together and the smallest shape that
/// shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contradiction {
    /// The uids (or ids) of the rules, sorted.
    pub rules: Vec<String>,
    pub witness: Witness,
}

/// A shape every arrangement of which one of the rules flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Witness {
    pub shape: Shape,
    /// Each arrangement, the rules of the contradiction that flag it and
    /// the text of its files.
    pub arrangements: Vec<Flagged>,
    /// The order a rule of the contradiction forces on two declarations:
    /// every arrangement that has them the other way round is flagged by it.
    pub forced: Vec<Forced>,
}

/// One arrangement of a witness and who flags it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flagged {
    pub(crate) arrangement: Arrangement,
    pub by: Vec<String>,
    pub(crate) text: String,
}

/// A rule that wants `first` declared above `second`, by index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forced {
    pub(crate) first: usize,
    pub(crate) second: usize,
    pub(crate) by: Vec<String>,
}

/// A rule that flags every arrangement of its smallest such shape: the
/// rule is unsatisfiable by itself there, whatever the order, and is
/// reported as a contradiction with itself, never as a conflict with another
/// rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Single {
    pub rule: String,
    pub(crate) shape: Shape,
}

/// The rules of a cell, sorted, under one [`Setting`]: the key of a
/// verdict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CellKey {
    pub(crate) setting: Setting,
    pub(crate) rules: Vec<Assumption>,
}

/// The key of the flags of one rule: its assumption (uid and the digest
/// of what it asks) under the setting.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct FlagsKey {
    pub(crate) assumption: Assumption,
    pub(crate) setting: Setting,
}

/// What the search of a cell fixes besides its rules: the key of flags and
/// of the verdict.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct Setting {
    pub(crate) language: String,
    pub(crate) bound: usize,
    pub(crate) tests: bool,
    pub(crate) hook: Option<String>,
    /// The digest of the text of every package the shapes render to: moves
    /// when the renderer, the alphabet or the enumeration does.
    pub(crate) renderer: String,
    /// The plugins that read the rendered files and the CEL libraries the
    /// checks call, with their versions.
    pub(crate) provider: String,
    /// The build of Lighthouse: its attribute builders and built-in checks.
    pub(crate) tool: String,
    /// The digest of the projects that inject the language, which the params
    /// of a rule do not hold (they decide the attributes, not the rule), so
    /// they are part of the key and not of the assumption.
    pub(crate) injected: String,
}

/// What a search depends on besides its cell and bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Provenance {
    pub(crate) renderer: String,
    pub(crate) provider: String,
    pub(crate) tool: String,
    pub(crate) injected: String,
}

/// The packages of the scratch project a rule flags, by index, sorted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Flags(pub(crate) Vec<usize>);

impl Setting {
    /// The setting of a search with this alphabet.
    pub(crate) fn new(
        language: Language,
        alphabet: Alphabet,
        bound: usize,
        provenance: Provenance,
    ) -> Self {
        Self {
            language: language.id().to_owned(),
            bound,
            tests: alphabet.tests,
            hook: alphabet.hook.map(str::to_owned),
            renderer: provenance.renderer,
            provider: provenance.provider,
            tool: provenance.tool,
            injected: provenance.injected,
        }
    }
}

impl Verdict {
    /// A verdict that says nothing: the search could not be done.
    pub(crate) fn incomplete(reasons: Vec<Incomplete>) -> Self {
        Self {
            contradictions: Vec::new(),
            single: Vec::new(),
            basis: Basis::Incomplete(reasons),
        }
    }
}

/// The contradictions among the shapes of the setting, given which packages
/// each rule flags.
pub(super) fn judge(setting: &Setting, flags: &BTreeMap<Assumption, BTreeSet<usize>>) -> Verdict {
    let Ok(language) = Language::of(&setting.language) else {
        return Verdict::incomplete(vec![Incomplete::NoRenderer(setting.language.clone())]);
    };
    let alphabet = Alphabet {
        tests: setting.tests,
        hook: setting.hook.as_deref().and_then(super::hook_named),
    };
    let shapes = match enumerate(language, alphabet, setting.bound) {
        Ok(shapes) => shapes,
        Err(why) => return Verdict::incomplete(vec![why]),
    };
    let table = Table::of(&shapes, flags);
    let search = Search::over(&table, flags.keys(), setting.bound);
    let basis = if search.reasons.is_empty() {
        Basis::Bounded(Bounded {
            declarations: setting.bound,
            alphabet: describe(language, alphabet),
            renderer: setting.renderer.clone(),
            params: flags.keys().cloned().collect(),
        })
    } else {
        Basis::Incomplete(search.reasons.clone())
    };
    Verdict {
        contradictions: search
            .nogoods
            .iter()
            .filter(|env| env.len() > 1)
            .map(|env| table.contradiction(env, search.shapes[env], language, alphabet))
            .collect(),
        single: search
            .nogoods
            .iter()
            .filter(|env| env.len() == 1)
            .flat_map(|env| env.iter().map(|rule| (rule, search.shapes[env])))
            .map(|(rule, at)| Single {
                rule: rule.uid.clone(),
                shape: table.rows[at].shape.clone(),
            })
            .collect(),
        basis,
    }
}

/// The verdict on the cell: the flags of each rule read, and judged.
fn verdict(graph: &Graph, cell: &CellKey) -> Result<Verdict, Error> {
    let mut flags = BTreeMap::new();
    for assumption in &cell.rules {
        let key = FlagsKey {
            assumption: assumption.clone(),
            setting: cell.setting.clone(),
        };
        let Some(known) = graph.input(&FLAGS, &key)? else {
            let reason = format!("the flags of `{}` are not known", assumption.uid);
            return Ok(Verdict::incomplete(vec![Incomplete::Failed(reason)]));
        };
        flags.insert(assumption.clone(), known.0.iter().copied().collect());
    }
    Ok(judge(&cell.setting, &flags))
}

fn describe(language: Language, alphabet: Alphabet) -> String {
    format!(
        "{}: declarations{}{}",
        language.id(),
        if alphabet.tests { ", tests" } else { "" },
        alphabet
            .hook
            .map_or(String::new(), |hook| format!(", hook {hook}")),
    )
}
