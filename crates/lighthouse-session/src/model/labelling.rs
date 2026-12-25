//! Where the labels of a rule come from, and the labels.

use std::path::PathBuf;

use lighthouse_ml::labels::{Labels, Sample, Table};
use lighthouse_model::Judged;
use lighthouse_spec::Rule;
use lighthouse_store::Records;

use crate::environment::User;
use crate::{Result, Session};

/// What the labels of a rule are drawn from.
#[derive(Clone, Default)]
pub struct Labelling {
    /// The directory this project is found from, and the one a relative
    /// repository is under.
    pub dir: PathBuf,
    /// The repositories the labels are about; this project when empty.
    pub repos: Vec<Repo>,
    /// The table of reviewed findings, when there is one.
    pub table: Option<PathBuf>,
    pub config: Option<PathBuf>,
    /// What of the user's own their projects are loaded with.
    pub user: User,
}

impl Labelling {
    /// The session of each repository, in order. The first repository's root
    /// is the store of datasets and models of all of them: one model is
    /// trained on the labels of every repository, and each finds it there.
    pub(crate) fn sessions(&self) -> Result<Vec<(Repo, Session)>> {
        let repos = if self.repos.is_empty() {
            vec![Repo {
                name: None,
                root: self.dir.clone(),
            }]
        } else {
            let at = |repo: &Repo| Repo {
                name: repo.name.clone(),
                root: self.dir.join(&repo.root),
            };
            self.repos.iter().map(at).collect()
        };
        let mut sessions: Vec<(Repo, Session)> = Vec::new();
        for repo in repos {
            let root = repo
                .root
                .canonicalize()
                .map_err(|e| format!("{}: {e}", repo.root.display()))?;
            let session = Session::load(&root, self.config.as_deref(), &self.user)?;
            let session = match sessions.first() {
                Some((_, first)) => session.stored_in(&first.store),
                None => session,
            };
            sessions.push((repo, session));
        }
        Ok(sessions)
    }

    /// The table of reviewed findings, restricted to the rows of `repo`.
    pub(crate) fn table_of<'a>(&'a self, repo: &'a Repo) -> Option<Table<'a>> {
        self.table.as_deref().map(|file| Table {
            file,
            repo: repo.name.as_deref(),
        })
    }
}

/// A repository the labels are about.
#[derive(Clone)]
pub struct Repo {
    /// The name the rows of the table of reviewed findings use (the `repo`
    /// column).
    pub name: Option<String>,
    pub root: PathBuf,
}

impl Repo {
    /// The repository a `name=dir` names.
    pub fn parse(spec: &str) -> Result<Self> {
        let (name, dir) = spec
            .split_once('=')
            .ok_or_else(|| format!("`{spec}` is not name=dir"))?;
        Ok(Self {
            name: Some(name.to_owned()),
            root: PathBuf::from(dir),
        })
    }
}

/// The labels of `rule` in the project of `session`: its judgments, the
/// rows of the table, and the `examples` the caller checked. A label
/// attributed to the model `exclude_model` is left out.
pub(crate) fn labels(
    session: &Session,
    rule: &Rule,
    table: Option<&Table>,
    exclude_model: Option<&str>,
    examples: Vec<Sample>,
) -> Result<Vec<Sample>> {
    let judgments = Records::read(&session.root)?
        .judgments
        .into_iter()
        .map(|event| event.spec)
        .filter(|spec| {
            spec.rule_uid
                .as_deref()
                .is_some_and(|uid| rule.uid() == Some(uid))
                || spec.rule == rule.id()
        })
        .map(|spec| Judged {
            fingerprint: spec.fingerprint,
            meaning_version: spec.meaning_version,
            judgment: spec.judgment,
            by: spec.was_attributed_to,
        })
        .collect();
    Labels {
        judgments,
        rule,
        table,
        exclude_model,
        examples,
    }
    .collect()
}
