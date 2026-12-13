//! The plugin of one pack: the checks and fixers its decisions compile into,
//! and what only code provides for it (the fallback text language of `core`).

use std::sync::Arc;

use lighthouse_model::GeneratedSpec;
use lighthouse_plugin::{LanguageProvider, Plugin, PluginManifest, Rule};
use lighthouse_spec::Catalog;

use crate::{
    Composition, Error,
    bundled::{CORE, core_pack},
    check::Check,
    fix::Fixer,
    graph::Pulls,
};

/// A plugin whose rules and fixers are the decisions of one catalog pack.
pub struct Checks {
    pulls: Arc<Pulls>,
    manifest: PluginManifest,
    checks: Vec<Check>,
    fixers: Vec<Fixer>,
    languages: fn() -> Vec<Box<dyn LanguageProvider>>,
}

impl Checks {
    /// Builds the checks and fixers of every decision in pack `id` whose check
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

    /// Like [`new`](Self::new), pulling the facts as `pulls` does: what the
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
        for decision in catalog.decisions().filter(|d| d.id().starts_with(&prefix)) {
            checks.extend(Check::new(comp, decision)?);
            fixers.extend(Fixer::new(comp, decision)?);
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

    /// The facts of the checks, pulled from the graph.
    fn pulling(&self) -> Option<std::sync::Arc<dyn lighthouse_plugin::Pulling>> {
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
    fn rules(&self) -> Vec<Box<dyn Rule>> {
        self.checks
            .iter()
            .cloned()
            .map(|c| Box::new(c) as Box<dyn Rule>)
            .collect()
    }

    /// One fixer per decision of the pack that has a `fix`.
    fn fixers(&self) -> Vec<Box<dyn lighthouse_plugin::Fixer>> {
        self.fixers
            .iter()
            .cloned()
            .map(|f| Box::new(f) as Box<dyn lighthouse_plugin::Fixer>)
            .collect()
    }
}
