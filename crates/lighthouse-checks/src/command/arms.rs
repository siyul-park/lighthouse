//! The command blocks of a rule, by the languages they serve: the rule's own
//! `check` of `type: command`, which serves every language that does not give
//! its own, and the blocks of the languages. A language whose block is of
//! another `type` is served by that type, not by the rule's own command.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use lighthouse_spec::{CheckKind, CommandCheck, GlobSet, Program, Rule, glob_set};

use crate::Error;

/// The command blocks of a rule.
pub(crate) struct Arms {
    default: Option<Block>,
    languages: BTreeMap<String, Block>,
    /// The languages that give a block of another type.
    elsewhere: BTreeSet<String>,
}

impl Arms {
    /// The command blocks of `rule`; `None` when it has none.
    pub(crate) fn new(rule: &Rule) -> Result<Option<Self>, Error> {
        fn command(kind: &CheckKind) -> Option<&CommandCheck> {
            match kind {
                CheckKind::Command(command) => Some(command),
                CheckKind::Cel(_) | CheckKind::Model(_) => None,
            }
        }
        let default = rule
            .check
            .as_ref()
            .and_then(|check| command(&check.kind))
            .map(|check| Block::new(rule, check))
            .transpose()?;
        let mut languages = BTreeMap::new();
        let mut elsewhere = BTreeSet::new();
        for (id, spec) in &rule.languages {
            let Some(check) = &spec.check else {
                continue;
            };
            match command(&check.kind) {
                Some(check) => {
                    languages.insert(id.clone(), Block::new(rule, check)?);
                }
                None => {
                    elsewhere.insert(id.clone());
                }
            }
        }
        Ok(
            (default.is_some() || !languages.is_empty()).then_some(Self {
                default,
                languages,
                elsewhere,
            }),
        )
    }

    /// The block for the files of `language`: the one the language gives,
    /// else the rule's own unless the language gives another type.
    pub(crate) fn of(&self, language: &str) -> Option<&Block> {
        self.languages.get(language).or_else(|| {
            self.default
                .as_ref()
                .filter(|_| !self.elsewhere.contains(language))
        })
    }

    /// The program for the files of `language`.
    pub(crate) fn program_of(&self, language: &str) -> Option<&Program> {
        self.of(language).map(|block| &block.program)
    }

    /// Whether `language` gives a command block of its own.
    pub(crate) fn is_language(&self, language: &str) -> bool {
        self.languages.contains_key(language)
    }

    /// The rule's own block, which every language without its own is run by.
    pub(crate) fn own(&self) -> Option<&Block> {
        self.default.as_ref()
    }

    /// Every program: the rule's own first, then the languages'.
    pub(crate) fn programs(&self) -> impl Iterator<Item = &Program> {
        self.default
            .iter()
            .chain(self.languages.values())
            .map(|block| &block.program)
    }
}

/// One command block, compiled: the program and the files it is run for.
pub(crate) struct Block {
    pub(crate) program: Program,
    files: Option<GlobSet>,
}

impl Block {
    fn new(rule: &Rule, check: &CommandCheck) -> Result<Self, Error> {
        let files = (!check.files.is_empty())
            .then(|| glob_set(&check.files))
            .transpose()
            .map_err(|e| Error::invalid(&rule.title, e.to_string()))?;
        Ok(Self {
            program: check.program.clone(),
            files,
        })
    }

    /// Whether the program is run for `path`.
    pub(crate) fn selects(&self, path: &Path) -> bool {
        self.files.as_ref().is_none_or(|files| files.is_match(path))
    }
}
