//! The plugin of one pack: the checks and fixers its rules compile into,
//! and what only code provides for it (the fallback text language of `core`).

use std::sync::Arc;

use lighthouse_model::GeneratedSpec;
use lighthouse_plugin::{Checker, LanguageProvider, Plugin, PluginManifest};
use lighthouse_spec::Catalog;

use crate::{
    Composition, Error,
    bundled::{CORE, core_pack},
    check::RuleChecker,
    fix::Fixer,
    graph::Pulls,
};

/// A plugin whose checkers and fixers are the catalog rules of one pack.
pub struct Checks {
    pulls: Arc<Pulls>,
    manifest: PluginManifest,
    checks: Vec<RuleChecker>,
    fixers: Vec<Fixer>,
    languages: fn() -> Vec<Box<dyn LanguageProvider>>,
}

impl Checks {
    /// Builds the checks and fixers of every rule in pack `id` whose check
    /// is `cel` (or another program this crate runs) or that has a `fix`.
    pub fn new(comp: &Composition, id: &str, catalog: &Catalog) -> Result<Self, Error> {
        Self::with(comp, id, catalog, Pulls::of(comp, catalog)?)
    }

    /// The checks of each of the packs `ids` of `catalog` (one result for
    /// each), over the attributes of the catalog compiled once for all of
    /// them; the error is theirs.
    pub fn all<'a>(
        comp: &Composition,
        ids: impl IntoIterator<Item = &'a str>,
        catalog: &Catalog,
    ) -> Result<Vec<Result<Self, Error>>, Error> {
        let pulls = Pulls::of(comp, catalog)?;
        Ok(ids
            .into_iter()
            .map(|id| Self::with(comp, id, catalog, pulls.clone()))
            .collect())
    }

    /// Like [`new`](Self::new), pulling the attributes as `pulls` does: what the
    /// other packs of `catalog` are made over.
    pub(crate) fn with(
        comp: &Composition,
        id: &str,
        catalog: &Catalog,
        pulls: Arc<Pulls>,
    ) -> Result<Self, Error> {
        let prefix = format!("{id}/");
        let mut checks = Vec::new();
        let mut fixers = Vec::new();
        for rule in catalog.rules().filter(|d| d.id().starts_with(&prefix)) {
            checks.extend(RuleChecker::new(comp, rule)?);
            fixers.extend(Fixer::new(comp, rule)?);
        }
        let languages: fn() -> _ = if id == CORE {
            core_pack::languages
        } else {
            Vec::new
        };
        Ok(Self {
            pulls,
            manifest: PluginManifest {
                id: id.to_owned(),
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            checks,
            fixers,
            languages,
        })
    }

    /// Whether the pack has no checks.
    pub fn is_empty(&self) -> bool {
        self.checks.is_empty()
    }
}

impl Plugin for Checks {
    /// The pack id with this crate's version.
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    /// The attributes of the checks, pulled from the graph.
    fn attribute_source(&self) -> Option<std::sync::Arc<dyn lighthouse_plugin::AttributeSource>> {
        Some(self.pulls.clone())
    }

    /// The generated-code markers of the manifest of `core`.
    fn generated(&self) -> GeneratedSpec {
        if self.manifest.id == CORE {
            core_pack::generated()
        } else {
            GeneratedSpec::default()
        }
    }

    /// The language providers only code provides.
    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        (self.languages)()
    }

    /// One rule per check, in catalog order.
    fn checkers(&self) -> Vec<Box<dyn Checker>> {
        self.checks
            .iter()
            .cloned()
            .map(|c| Box::new(c) as Box<dyn Checker>)
            .collect()
    }

    /// One fixer per rule of the pack that has a `fix`.
    fn fixers(&self) -> Vec<Box<dyn lighthouse_plugin::Fixer>> {
        self.fixers
            .iter()
            .cloned()
            .map(|f| Box::new(f) as Box<dyn lighthouse_plugin::Fixer>)
            .collect()
    }
}
