//! Environments, labels and nogoods, the part of an assumption-based truth
//! maintenance system (de Kleer 1986) the search needs. An
//! assumption is a rule; an environment is a set of them; the label of a
//! datum is the minimal environments it holds in; a nogood is a minimal
//! environment that cannot hold together. Nothing here runs a rule: the
//! callers give which rules flag which arrangements.

#[cfg(test)]
mod tests;

use std::collections::BTreeSet;

use lighthouse_protocol::hash;
use lighthouse_spec::{Error, Rule};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

/// The most rules whose hitting sets are enumerated: every subset is
/// tried, so the work doubles with each.
const MAX_RULES: usize = 10;

/// A rule as an assumption: its key and the `digest` of what it asks, so
/// a rule that changed (or runs with other options) is another assumption.
/// A rule that later gains a uid is another assumption too.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Assumption {
    pub uid: String,
    pub digest: String,
}

impl Assumption {
    /// The assumption `rule` is when it runs with the `configured`
    /// options for `language` and reads attributes with `attributes`; see
    /// `digest`.
    pub(super) fn of(
        rule: &Rule,
        configured: &Map<String, Value>,
        language: Option<&str>,
        attributes: &lighthouse_spec::AttributeParams,
    ) -> Result<Self, Error> {
        Ok(Self {
            uid: rule.key().to_owned(),
            digest: digest(rule, configured, language, attributes)?,
        })
    }
}

/// A sorted set of assumptions.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(super) struct Env(BTreeSet<Assumption>);

impl Env {
    /// The environment of these assumptions.
    pub(super) fn new(assumptions: impl IntoIterator<Item = Assumption>) -> Self {
        Self(assumptions.into_iter().collect())
    }

    /// How many it holds.
    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether it holds none.
    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// What it holds, in order.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Assumption> {
        self.0.iter()
    }

    /// Whether `assumption` is in this environment.
    pub(super) fn has(&self, assumption: &Assumption) -> bool {
        self.0.contains(assumption)
    }

    /// Whether every assumption of this environment is in `other`.
    fn is_subset(&self, other: &Self) -> bool {
        self.0.is_subset(&other.0)
    }

    /// The assumptions of both.
    fn union(&self, other: &Self) -> Self {
        Self(self.0.union(&other.0).cloned().collect())
    }

    /// This environment without `assumption`.
    fn without(&self, assumption: &Assumption) -> Self {
        let mut rest = self.0.clone();
        rest.remove(assumption);
        Self(rest)
    }
}

/// A minimal antichain of environments: none is a subset of another.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Label(BTreeSet<Env>);

impl Label {
    /// What it holds, in order.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Env> {
        self.0.iter()
    }

    /// The label of both data holding: the unions of an environment of each,
    /// kept minimal.
    fn product(&self, other: &Self) -> Self {
        Self::new(
            self.0
                .iter()
                .flat_map(|a| other.0.iter().map(move |b| a.union(b))),
        )
    }

    /// The label of these environments, kept minimal.
    fn new(envs: impl IntoIterator<Item = Env>) -> Self {
        let mut label = Self::default();
        for env in envs {
            label.insert(env);
        }
        label
    }

    /// Keeps `env` and drops the stored supersets of it, unless a stored
    /// environment is a subset of it; whether it was kept.
    fn insert(&mut self, env: Env) -> bool {
        if self.0.iter().any(|stored| stored.is_subset(&env)) {
            return false;
        }
        self.0.retain(|stored| !env.is_subset(stored));
        self.0.insert(env);
        true
    }

    /// Whether `env` is stored.
    fn contains(&self, env: &Env) -> bool {
        self.0.contains(env)
    }
}

/// The minimal environments that cannot hold together. An environment with a
/// stored subset is never stored, so it is never reported again.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Nogoods(Label);

impl Nogoods {
    /// Stores `env` and drops the stored supersets of it; whether it was
    /// stored. A nogood with a stored subset is refused, and so is the empty
    /// environment: it would rule out every environment, which says nothing
    /// about rules.
    pub(super) fn insert(&mut self, env: Env) -> bool {
        debug_assert!(!env.is_empty(), "the empty environment is no nogood");
        !env.is_empty() && self.0.insert(env)
    }

    /// Whether `env` is one of the nogoods.
    pub(super) fn contains(&self, env: &Env) -> bool {
        self.0.contains(env)
    }

    /// What it holds, in order.
    pub(super) fn iter(&self) -> impl Iterator<Item = &Env> {
        self.0.iter()
    }
}

/// Why the hitting sets are not found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unsolved {
    /// More rules than [`MAX_RULES`] flag the arrangements. The
    /// caller reports the cell as `basis: incomplete`, never as "no
    /// conflict".
    TooMany(usize),
    /// The shape has no arrangement, so nothing can be flagged.
    NoArrangement,
}

impl std::fmt::Display for Unsolved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooMany(n) => write!(
                f,
                "{n} rules flag the arrangements; at most {MAX_RULES} are combined"
            ),
            Self::NoArrangement => f.write_str("no arrangement to flag"),
        }
    }
}

impl std::error::Error for Unsolved {}

/// Whether `env` is a minimal witness: it flags every arrangement, and
/// removing any one rule leaves an arrangement unflagged.
pub(super) fn is_minimal_hitting(env: &Env, flagged: &[Env]) -> bool {
    is_hitting(env, flagged)
        && env
            .iter()
            .all(|assumption| !is_hitting(&env.without(assumption), flagged))
}

/// The minimal sets of rules that flag every arrangement: the label of
/// "every arrangement is flagged", the product, kept minimal, of the labels
/// `{{D} : D flags a}` of the arrangements. An arrangement no rule flags
/// leaves no set.
pub(super) fn hitting_sets(flagged: &[Env]) -> Result<Label, Unsolved> {
    let rules: BTreeSet<&Assumption> = flagged.iter().flat_map(Env::iter).collect();
    if rules.len() > MAX_RULES {
        return Err(Unsolved::TooMany(rules.len()));
    }
    let mut labels = flagged
        .iter()
        .map(|f| Label::new(f.iter().map(|a| Env::new([a.clone()]))));
    let first = labels.next().ok_or(Unsolved::NoArrangement)?;
    Ok(labels.fold(first, |all, one| all.product(&one)))
}

/// Everything about a rule that changes which arrangements it flags, as
/// one digest: how its check is written, what it means (requirement,
/// severity, scope, option schema) and the effective options it runs with:
/// the `configured` ones resolved for `language` (defaults applied), so a
/// configuration that spells a default out is the same identity as one that
/// leaves it out. Fails as [`Rule::resolve_options`] does, on an option
/// the rule does not declare or a value of the wrong type. `attributes`
/// are the resolved params of the attributes it reads, by id.
/// The one definition of that identity: the cache of a witness search keys on
/// it too, so a stored answer and an assumption never disagree about what
/// changed.
fn digest(
    rule: &Rule,
    configured: &Map<String, Value>,
    language: Option<&str>,
    attributes: &lighthouse_spec::AttributeParams,
) -> Result<String, Error> {
    let options = rule.resolve_options(configured, language)?;
    let mut identity = json!({
        "check": rule.check_revision(language),
        "meaning": rule.meaning_version(),
        "options": options,
    });
    // The params of the attributes it reads are what it runs with too; a
    // rule that reads none keeps the identity it always had.
    if !attributes.is_empty() {
        identity["attributes"] = json!(attributes);
    }
    Ok(hash::short_digest(&identity, 8))
}

/// Whether `env` flags every arrangement: it holds a rule of each
/// `flagged` (the rules that flag one arrangement). The shape is then
/// unsatisfiable under `env`.
fn is_hitting(env: &Env, flagged: &[Env]) -> bool {
    flagged
        .iter()
        .all(|f| f.iter().any(|assumption| env.has(assumption)))
}
