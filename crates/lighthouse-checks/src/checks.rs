//! The plugin of one pack: the checks and fixers its decisions compile into,
//! and what only code provides for it (the fallback text language of `core`).

use std::sync::Arc;

use lighthouse_model::GeneratedSpec;
use lighthouse_plugin::{LanguageProvider, Plugin, PluginManifest, Rule};
use lighthouse_spec::Catalog;

use crate::{
    Composition, Error,
    attribute::Attributes,
    bundled::{CORE, core_pack},
    check::Check,
    fix::Fixer,
};

/// A plugin whose rules and fixers are the decisions of one catalog pack.
pub struct Checks {
    attributes: Arc<Attributes>,
    manifest: PluginManifest,
    checks: Vec<Check>,
    fixers: Vec<Fixer>,
    languages: fn() -> Vec<Box<dyn LanguageProvider>>,
}

impl Checks {
    /// Builds the checks and fixers of every decision in pack `id` whose check
    /// is `cel` (or another program this crate runs) or that has a `fix`.
    pub fn new(comp: &Composition, id: &str, catalog: &Catalog) -> Result<Self, Error> {
        let attributes = Arc::new(Attributes::new(comp, catalog)?);
        Self::with(comp, id, catalog, attributes)
    }

    /// Like [`new`](Self::new), over the attributes of `catalog` compiled
    /// once for all its packs.
    pub(crate) fn with(
        comp: &Composition,
        id: &str,
        catalog: &Catalog,
        attributes: Arc<Attributes>,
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
            attributes,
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
        Some(Arc::new(crate::graph::Pulls::new(self.attributes.clone())))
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
