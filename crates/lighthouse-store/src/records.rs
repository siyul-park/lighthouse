//! Reading the judgment log without the cache: the judgments that are labels,
//! and the revisions that bind models to rules.

use std::{collections::BTreeMap, path::Path};

use crate::{Error, JudgmentRecord, RevisionRecord, RevisionSpec, Store, log};

/// What the judgment log of a project holds.
#[derive(Clone, Debug, Default)]
pub struct Records {
    /// Every judgment, with the suppressions that go with it.
    pub judgments: Vec<JudgmentRecord>,
    pub revisions: Vec<RevisionRecord>,
    /// What the reader skipped.
    pub(crate) notices: Vec<String>,
}

impl Records {
    /// The records of the project at `root`; none when it has no log.
    pub fn read(root: &Path) -> Result<Self, Error> {
        log::read(&Store::log_path_in(root))
    }

    /// What the reader skipped: a last line cut short, a suppression that
    /// goes with no judgment.
    pub fn notices(&self) -> &[String] {
        &self.notices
    }

    /// The latest revision of `rule` (its uid, else its name), in log order.
    pub fn latest(&self, rule: &str) -> Option<&RevisionRecord> {
        self.revisions
            .iter()
            .rev()
            .find(|revision| revision.spec.rule == rule)
    }

    /// The model each rule is bound to by its latest revision, by the
    /// rule's uid (its name when it has none). A revision that binds no
    /// model unbinds it.
    pub fn attached(&self) -> BTreeMap<String, String> {
        let mut bound = BTreeMap::new();
        for revision in &self.revisions {
            let spec = &revision.spec;
            match &spec.model {
                Some(model) => bound.insert(spec.rule.clone(), model.clone()),
                None => bound.remove(&spec.rule),
            };
        }
        bound
    }
}

/// Appends a revision to the log of the project at `root` and returns its id.
pub fn append_revision(root: &Path, spec: RevisionSpec) -> Result<String, Error> {
    let id = log::id_of(&spec)?;
    let line = log::line(&id, spec)?;
    log::append(&Store::log_path_in(root), &[line])?;
    Ok(id)
}
