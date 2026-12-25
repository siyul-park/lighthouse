use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use lighthouse_model::{GeneratedSpec, ucm::Capability};

use crate::{
    AttributeSource, CelCatalog, CelLibrary, Checker, Error, Fixer, LanguageManifest,
    LanguageProvider, ModelClient, Plugin, PluginManifest,
};

/// The registered plugins and everything they contribute. `register` is atomic,
/// so a registry never holds a half-registered plugin.
#[derive(Default)]
pub struct Registry {
    plugins: Vec<PluginManifest>,
    ignores: Vec<(String, Vec<String>)>,
    generated: Vec<(String, GeneratedSpec)>,
    languages: Vec<Language>,
    checkers: BTreeMap<String, Box<dyn Checker>>,
    fixers: BTreeMap<String, Box<dyn Fixer>>,
    models: BTreeMap<String, Box<dyn ModelClient>>,
    libraries: Vec<Box<dyn CelLibrary>>,
    attribute_source: Option<Arc<dyn AttributeSource>>,
}

impl Registry {
    /// Registers atomically: on error nothing from `plugin` is kept.
    pub fn register(&mut self, plugin: &dyn Plugin) -> Result<(), Error> {
        let manifest = plugin.manifest().clone();
        if self.has_plugin(&manifest.id) {
            return Err(Error::Duplicate(manifest.id));
        }
        let languages = plugin.languages();
        let rules = plugin.checkers();
        let fixers = plugin.fixers();
        let models = plugin.models();
        let libraries = plugin.cel_libraries();
        let ignores = plugin.ignores();
        let generated = plugin.generated();
        let attribute_source = plugin.attribute_source();
        if let (Some(have), Some(new)) = (&self.attribute_source, &attribute_source)
            && !Arc::ptr_eq(have, new)
        {
            return Err(Error::AttributeSource(manifest.id));
        }
        let id = manifest.id.as_str();
        let own = |model: &str| model == id;
        let qualified = |item: &str| plugin_of(item) == id && item.contains('/');
        claim(
            models.iter().map(|m| m.manifest().id.as_str()),
            own,
            |m| self.models.contains_key(m),
            id,
        )?;
        self.check_languages(&languages)?;
        claim(
            rules.iter().map(|r| r.manifest().id.as_str()),
            qualified,
            |r| self.checkers.contains_key(r),
            id,
        )?;
        claim(
            fixers.iter().map(|f| f.manifest().id.as_str()),
            qualified,
            |f| self.fixers.contains_key(f),
            id,
        )?;

        self.check_libraries(&libraries, id)?;

        let id = manifest.id.clone();
        self.ignores.push((id.clone(), ignores));
        self.generated.push((id.clone(), generated));
        self.plugins.push(manifest);
        self.languages
            .extend(languages.into_iter().map(|provider| Language {
                plugin: id.clone(),
                provider,
            }));
        // Regular providers by descending priority (registration order among
        // equals), then the fallback ones: the first provider matching a file wins.
        self.languages.sort_by_key(|l| {
            let manifest = l.provider.manifest();
            (
                manifest.fallback,
                Reverse(if manifest.fallback {
                    0
                } else {
                    manifest.priority
                }),
            )
        });
        self.checkers
            .extend(rules.into_iter().map(|r| (r.manifest().id.clone(), r)));
        self.fixers
            .extend(fixers.into_iter().map(|f| (f.manifest().id.clone(), f)));
        self.models
            .extend(models.into_iter().map(|m| (m.manifest().id.clone(), m)));
        self.libraries.extend(libraries);
        self.attribute_source = attribute_source.or(self.attribute_source.take());
        Ok(())
    }

    /// Pulls the attributes with `pulling` from now on, in place of what a plugin
    /// registered: for the plugin that stacks on the others a catalog they
    /// were not made from. Plugins registered after it bring this one.
    pub fn replace_attribute_source(&mut self, attribute_source: Arc<dyn AttributeSource>) {
        self.attribute_source = Some(attribute_source);
    }

    /// What the attributes of the rules are pulled with, when a plugin supplies it.
    pub fn attribute_source(&self) -> Option<&dyn AttributeSource> {
        self.attribute_source.as_deref()
    }

    /// The `ignores` of each registered plugin, by plugin id, in the order
    /// the plugins were registered.
    pub fn ignores(&self) -> impl Iterator<Item = (&str, &[String])> {
        self.ignores
            .iter()
            .map(|(id, p)| (id.as_str(), p.as_slice()))
    }

    /// The `generated` of each registered plugin, by plugin id, in the order
    /// the plugins were registered.
    pub fn generated(&self) -> impl Iterator<Item = (&str, &GeneratedSpec)> {
        self.generated.iter().map(|(id, g)| (id.as_str(), g))
    }

    /// The CEL libraries of the registered plugins and their function catalog.
    pub fn cel(&self) -> CelCatalog<'_> {
        CelCatalog::new(&self.libraries)
    }

    /// The model with this id.
    pub fn model(&self, id: &str) -> Option<&dyn ModelClient> {
        self.models.get(id).map(Box::as_ref)
    }

    /// The fixer with this qualified id.
    pub fn fixer(&self, id: &str) -> Option<&dyn Fixer> {
        self.fixers.get(id).map(Box::as_ref)
    }

    /// Sorted by id.
    pub fn fixers(&self) -> impl Iterator<Item = &dyn Fixer> {
        self.fixers.values().map(Box::as_ref)
    }

    /// The libraries of a plugin are named after it, and neither a library nor
    /// a function (a name and the kind of value it is called on) is provided
    /// twice, within the plugin or against the registered ones.
    fn check_libraries(
        &self,
        libraries: &[Box<dyn CelLibrary>],
        plugin: &str,
    ) -> Result<(), Error> {
        let mut ids = BTreeSet::new();
        let mut functions: BTreeMap<(&str, Option<&str>), &str> = self
            .cel()
            .functions()
            .into_iter()
            .map(|c| {
                (
                    (c.function.name.as_str(), c.function.receiver.as_deref()),
                    c.library,
                )
            })
            .collect();
        for library in libraries {
            let manifest = library.manifest();
            if plugin_of(&manifest.id) != plugin || !manifest.id.contains('/') {
                return Err(Error::Prefix {
                    plugin: plugin.to_owned(),
                    id: manifest.id.clone(),
                });
            }
            if !ids.insert(manifest.id.as_str())
                || self
                    .libraries
                    .iter()
                    .any(|l| l.manifest().id == manifest.id)
            {
                return Err(Error::Duplicate(manifest.id.clone()));
            }
            for function in &manifest.functions {
                let key = (function.name.as_str(), function.receiver.as_deref());
                if let Some(other) = functions.insert(key, manifest.id.as_str()) {
                    return Err(Error::Failed(format!(
                        "CEL function `{}` is provided by both `{other}` and `{}`",
                        function.name, manifest.id
                    )));
                }
                let mut seen = BTreeSet::new();
                if let Some(o) = function.overloads.iter().find(|o| !seen.insert(&o.params)) {
                    return Err(Error::Failed(format!(
                        "CEL function `{}` of `{}` has the overload ({}) twice",
                        function.name,
                        manifest.id,
                        o.params.join(", ")
                    )));
                }
            }
        }
        Ok(())
    }

    fn check_languages(&self, languages: &[Box<dyn LanguageProvider>]) -> Result<(), Error> {
        let mut claimed: BTreeMap<String, String> = self
            .languages
            .iter()
            .flat_map(|x| aliases_of(x.provider.manifest()))
            .collect();
        let mut ids: BTreeSet<&str> = self
            .languages
            .iter()
            .map(|x| x.provider.manifest().id.as_str())
            .collect();
        for l in languages {
            let manifest = l.manifest();
            if !ids.insert(&manifest.id) {
                return Err(Error::Duplicate(manifest.id.clone()));
            }
            for (alias, id) in aliases_of(manifest) {
                if let Some(first) = claimed.insert(alias.clone(), id.clone())
                    && first != id
                {
                    return Err(Error::Alias {
                        alias,
                        first,
                        second: id,
                    });
                }
            }
        }
        Ok(())
    }

    /// The id of the language a name stands for, without regard to case: one
    /// of the aliases a provider declared.
    pub fn language_named(&self, name: &str) -> Option<&str> {
        let name = name.to_lowercase();
        self.languages
            .iter()
            .map(|l| l.provider.manifest())
            .find(|manifest| manifest.aliases.iter().any(|a| a.to_lowercase() == name))
            .map(|manifest| manifest.id.as_str())
    }

    /// The manifests of the registered plugins, in registration order.
    pub fn manifests(&self) -> &[PluginManifest] {
        &self.plugins
    }

    /// Whether a plugin with this id is registered.
    pub fn has_plugin(&self, id: &str) -> bool {
        self.plugins.iter().any(|m| m.id == id)
    }

    /// Regular providers by descending priority (registration order among
    /// equals), then fallback providers; the first provider matching a file
    /// wins.
    pub fn languages(&self) -> &[Language] {
        &self.languages
    }

    /// The language `id`, if one is registered.
    pub fn language(&self, id: &str) -> Option<&Language> {
        self.languages
            .iter()
            .find(|language| language.provider.manifest().id == id)
    }

    /// Whether the provider of the language `id` declares `capability`.
    pub fn provides(&self, id: &str, capability: Capability) -> bool {
        self.language(id)
            .is_some_and(|l| l.provider.manifest().capabilities.contains(&capability))
    }

    /// The rule with this qualified id.
    pub fn checker(&self, id: &str) -> Option<&dyn Checker> {
        self.checkers.get(id).map(Box::as_ref)
    }

    /// Sorted by id.
    pub fn checkers(&self) -> impl Iterator<Item = &dyn Checker> {
        self.checkers.values().map(Box::as_ref)
    }
}

/// A language provider with the id of the plugin that registered it.
pub struct Language {
    pub plugin: String,
    pub provider: Box<dyn LanguageProvider>,
}

/// Plugin id of a qualified `plugin/name` id.
pub fn plugin_of(id: &str) -> &str {
    id.split_once('/').map_or(id, |(plugin, _)| plugin)
}

/// Every id a plugin contributes is named as `named` demands, and neither
/// `taken` already nor repeated.
fn claim<'a>(
    ids: impl Iterator<Item = &'a str>,
    named: impl Fn(&str) -> bool,
    taken: impl Fn(&str) -> bool,
    plugin: &str,
) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for id in ids {
        if !named(id) {
            return Err(Error::Prefix {
                plugin: plugin.to_owned(),
                id: id.to_owned(),
            });
        }
        if taken(id) || !seen.insert(id) {
            return Err(Error::Duplicate(id.to_owned()));
        }
    }
    Ok(())
}

/// The aliases of a provider in lower case, each with the id it names.
fn aliases_of(manifest: &LanguageManifest) -> impl Iterator<Item = (String, String)> + '_ {
    manifest
        .aliases
        .iter()
        .map(|alias| (alias.to_lowercase(), manifest.id.clone()))
}
