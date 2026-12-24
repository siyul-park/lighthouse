use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    fs,
    path::Path,
    sync::OnceLock,
};

use lighthouse_model::{Resource, SCHEMA_URL_BASE, Spec, header, to_yaml, write_atomic};
use lighthouse_protocol::hash;
use rayon::prelude::*;

use crate::{
    Attribute, Env, Error, Pack, ProjectSpec, Projects, Rule, RuleSpec, Section, project,
    sources::{SourceLine, anchor, sections},
    validate,
};

use load::{Files, read_documents};
use merge::{assemble, check_local, merge_sections, resolve_examples};

mod attributes;
pub(crate) mod load;
mod merge;

const SOURCES_FILE: &str = "sources.yaml";
/// The pack and section the rules of a project's own layer belong to.
pub const LOCAL_PACK: &str = "local";
const LOCAL_SECTION: &str = "rules";

/// The files that lie beneath those of a layer, where an example of it may
/// find its `source`.
type Beneath = fn(&str) -> Option<&'static str>;

/// A set of packs with the sources they came from. A catalog is a layer:
/// `overlay` stacks the project-local layer on the bundled one.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    packs: Vec<Pack>,
    pub(crate) sources: Vec<SourceLine>,
    /// The `Project` documents of the layer; the standard projects of the
    /// packs derive from the rules and are not listed here.
    projects: Vec<Resource<ProjectSpec>>,
    /// Where each rule lies, by id: its pack, section and place in it.
    index: HashMap<String, [usize; 3]>,
    /// The `Attribute` documents of the layer.
    attributes: Vec<Attribute>,
    attribute_index: HashMap<String, usize>,
    /// The environment the layer was loaded against, with its natives.
    env: Option<Env>,
    /// Whether the reads of the layer wait for the layers below it: a local
    /// layer reads the attributes of the packs, which `overlay` finds.
    deferred: bool,
    /// Identifies this set of rules, once asked for; see [`Catalog::version`].
    version: OnceLock<String>,
    /// The projects `extends` can name: the standard ones of every pack, then
    /// the `Project` documents of the layer.
    shareable: Projects,
}

impl Catalog {
    /// Reads and validates the catalog under `dir`; see [`Catalog::from_files`].
    pub fn load(dir: &Path, cel: &Env) -> Result<Self, Error> {
        Self::from_files(load::read_dir(dir)?, cel)
    }

    /// The catalog root `dir` as one layer with the bundled catalog, as
    /// [`Catalog::with`] does for a plugin: a pack of the root may
    /// read what the bundled packs define, and a file of the root replaces the
    /// bundled file of its path (the root is that bundled pack's own source).
    pub fn load_over_embedded(dir: &Path, cel: &Env) -> Result<Self, Error> {
        let mut files = load::embedded();
        files.extend(load::read_dir(dir)?);
        Self::from_files(files, cel)
    }

    /// The catalog compiled into the binary, read against `cel`: the packs
    /// of the bundled plugins only. It is the text the build was made with,
    /// whose tests validate it in full, so it is not validated here. It is
    /// when it does not load, for the error that validation gives.
    pub fn embedded(cel: &Env) -> Result<Self, Error> {
        Self::default()
            .assembled(load::embedded(), alone)?
            .sealed(Some(cel), |_| Ok(()))
            .or_else(|error| {
                Self::from_files(load::embedded(), cel)?;
                Err(error)
            })
    }

    /// This catalog with the catalogs of language plugins added to it: the
    /// files of each, keyed relative to its own catalog root, as
    /// [`Catalog::read_files`] returns them. A pack of a plugin may use what
    /// the bundled packs define, their example files included, so what crosses
    /// them is validated over the union; the rules and attributes of this catalog are not validated
    /// again. Fails when a file has the path of a bundled one.
    pub fn with(&self, plugins: Files, cel: &Env) -> Result<Self, Error> {
        if let Some(path) = plugins.keys().find(|path| load::is_embedded(path)) {
            return Err(Error::layout(
                path,
                "a plugin catalog file has the path of a bundled one",
            ));
        }
        self.clone()
            .assembled(plugins, load::bundled_file)?
            .sealed(Some(cel), |union| validate::layer(union, cel, self))
    }

    /// The files of the catalog root `dir`, keyed by `/`-separated paths
    /// relative to it, as a plugin ships them.
    pub fn read_files(dir: &Path) -> Result<Files, Error> {
        load::read_dir(dir)
    }

    /// Builds a validated layer from files keyed by `/`-separated paths
    /// relative to the catalog root. Every YAML, TOML or JSON file outside a
    /// `testdata` directory holds documents of the kinds `Pack`, `Rule`,
    /// `Project` and `SourceMap`; a rule belongs to the pack its id
    /// names, and the pack lists it in a section.
    pub fn from_files(files: Files, cel: &Env) -> Result<Self, Error> {
        Self::default()
            .assembled(files, alone)?
            .sealed(Some(cel), |layer| {
                validate::layer(layer, cel, &Self::default())
            })
    }

    /// This catalog with the documents of `files` as packs with their rules,
    /// not yet sealed: packs by name, attributes by pack.
    fn assembled(mut self, files: Files, beneath: Beneath) -> Result<Self, Error> {
        let mut packs = Vec::new();
        let mut rules: Vec<(String, Rule)> = Vec::new();
        let read: Vec<_> = files
            .par_iter()
            .map(|(path, text)| read_documents(path, text))
            .collect();
        for ((path, _), loaded) in files.iter().zip(read) {
            let loaded = loaded?;
            packs.extend(loaded.packs.into_iter().map(|p| (path.clone(), p)));
            rules.extend(loaded.rules.into_iter().map(|d| (loaded.dir.clone(), d)));
            self.attributes.extend(loaded.attributes);
            self.projects.extend(loaded.projects);
            self.sources.extend(loaded.sources);
        }
        packs.sort_by(|a, b| a.1.metadata.name.cmp(&b.1.metadata.name));
        if let Some((path, pack)) = packs
            .iter()
            .find(|(_, new)| self.packs.iter().any(|p| p.id == new.metadata.name))
        {
            return Err(Error::layout(
                path,
                format!("pack `{}` is defined twice", pack.metadata.name),
            ));
        }
        self.packs
            .extend(assemble((&files, beneath), packs, rules)?);
        self.packs.sort_by(|a, b| a.id.cmp(&b.id));
        self.attributes.sort_by(|a, b| a.pack().cmp(b.pack()));
        for attribute in &self.attributes {
            let pack = attribute.pack();
            if !self.packs.iter().any(|p| p.id == pack) {
                return Err(Error::invalid(
                    attribute.id(),
                    format!("names pack `{pack}`, which is not defined"),
                ));
            }
        }
        Ok(self)
    }

    /// Builds the project-local layer from the files of
    /// `.lighthouse/rules`, keyed by file name. A `Rule` there has an
    /// id `local/<name>` and a CEL check (or none); the loader lists it in the
    /// `local` pack. A `Project` is a shareable configuration that `extends`
    /// can name. Examples must be inline.
    pub fn from_local(files: Files, cel: &Env) -> Result<Self, Error> {
        let mut catalog = Self::default();
        let mut rules = Vec::new();
        for (name, text) in &files {
            let loaded = read_documents(name, text)?;
            if let Some(pack) = loaded.packs.first() {
                return Err(Error::layout(
                    name,
                    format!("a local layer has no packs, found `{}`", pack.metadata.name),
                ));
            }
            catalog.projects.extend(loaded.projects);
            for attribute in loaded.attributes {
                check_local(name, attribute.id())?;
                catalog.attributes.push(attribute);
            }
            for rule in loaded.rules {
                check_local(name, rule.id())?;
                rules.push(rule);
            }
        }
        if !rules.is_empty() {
            catalog.packs.push(Pack {
                id: LOCAL_PACK.to_owned(),
                title: "Local rules".to_owned(),
                intro: "Rules of this project, from `.lighthouse/rules`.".to_owned(),
                sections: vec![Section {
                    id: LOCAL_SECTION.to_owned(),
                    title: "Rules".to_owned(),
                    intro: "Project-local rules with CEL checks.".to_owned(),
                    rules: rules
                        .into_iter()
                        .map(|d| resolve_examples((&files, alone), "", d))
                        .collect::<Result<_, _>>()?,
                }],
            });
        }
        catalog.deferred = true;
        catalog.sealed(Some(cel), |layer| {
            validate::layer(layer, cel, &Self::default())
        })
    }

    /// `base` with `local` on top. Local packs, sections and rules are
    /// added; into an existing pack or section only new sections or rules
    /// are merged, and the base title and intro win. The projects of both are
    /// kept. Each layer was validated as it was built, so only what crosses
    /// them is: unique ids and uids, supersession, and the projects `extends`
    /// names. Sources are validated per layer, not across layers.
    pub fn overlay(base: &Self, local: &Self) -> Result<Self, Error> {
        let mut merged = base.clone();
        for pack in &local.packs {
            match merged.packs.iter_mut().find(|p| p.id == pack.id) {
                None => merged.packs.push(pack.clone()),
                Some(into) => merge_sections(into, pack),
            }
        }
        merged.attributes.extend(local.attributes.iter().cloned());
        merged.sources.extend(local.sources.iter().cloned());
        merged.projects.extend(local.projects.iter().cloned());
        let merged = merged.sealed(None, |merged| validate::overlay(merged, local))?;
        validate::projects(&merged)?;
        Ok(merged)
    }

    /// Indexes the rules, has `validate` judge the layer, reads what the
    /// expressions of the layer (`read`, when it is a layer of its own) read of
    /// nodes, and settles what derives from the rules, once: the attributes
    /// each reads and the shareable projects.
    fn sealed(
        mut self,
        read: Option<&Env>,
        validate: impl FnOnce(&Self) -> Result<(), Error>,
    ) -> Result<Self, Error> {
        self.index = self
            .packs
            .iter()
            .enumerate()
            .flat_map(|(p, pack)| {
                pack.sections
                    .iter()
                    .enumerate()
                    .flat_map(move |(s, section)| {
                        section
                            .rules
                            .iter()
                            .enumerate()
                            .map(move |(d, rule)| (rule.id().to_owned(), [p, s, d]))
                    })
            })
            .collect();
        self.attribute_index = self
            .attributes
            .iter()
            .enumerate()
            .map(|(at, a)| (a.id().to_owned(), at))
            .collect();
        validate(&self)?;
        if let Some(cel) = read {
            self.env = Some(cel.clone());
            self.read_attributes(cel)?;
        }
        let natives = self.env.as_ref().map_or(&[][..], Env::natives);
        attributes::settle(
            &mut self.packs,
            &mut self.attributes,
            natives,
            !self.deferred,
        )?;
        self.version = OnceLock::new();
        self.shareable = Projects::new(
            project::standard(&self)
                .into_iter()
                .chain(self.projects.iter().cloned()),
        )?;
        Ok(self)
    }

    /// Why `rule`, or an attribute it reads, is not what a load requires of
    /// it: what [`Catalog::embedded`] leaves to the tests of the build, asked
    /// for the rules that are about to be shown to work.
    pub fn validate(&self, rule: &Rule) -> Result<(), Error> {
        let cel = self.env.as_ref().ok_or_else(|| {
            Error::invalid(rule.id(), "its catalog was not read against an environment")
        })?;
        validate::one(self, rule, cel)
    }

    /// What the rule reads that a subject of `language` has not: the natives
    /// not observed in the language and the attributes with no block for it,
    /// as `<subject>.<field>` and `<id>`. The rule may not apply to such a
    /// subject, where it reads one; nothing says it does, a read may be
    /// guarded.
    pub fn may_not_apply(&self, rule: &Rule, language: &str) -> Vec<String> {
        let uses = rule.attribute_use().in_block(language);
        let natives = uses.natives().iter().filter_map(|(label, _)| {
            self.env
                .iter()
                .flat_map(Env::natives)
                .find(|n| format!("{}.{}", n.subject.name(), n.field) == *label)
                .filter(|n| !n.languages.includes(language))
                .map(|_| label.clone())
        });
        let attributes = uses
            .closure_in(language)
            .iter()
            .filter_map(|id| self.attribute(id))
            .filter(|a| {
                let blocks = a.blocks();
                !blocks.contains("") && !blocks.contains(language)
            })
            .map(|a| a.id().to_owned());
        natives.chain(attributes).collect()
    }

    /// Every attribute, in the order its layer lists them.
    pub fn attributes(&self) -> &[Attribute] {
        &self.attributes
    }

    /// The attribute with this `<pack>/<name>` id.
    pub fn attribute(&self, id: &str) -> Option<&Attribute> {
        self.attributes.get(*self.attribute_index.get(id)?)
    }

    /// Records what the expressions of the layer read of nodes, so that the
    /// attributes they read can be found once the layer is sealed.
    fn read_attributes(&mut self, cel: &Env) -> Result<(), Error> {
        let fields: std::collections::BTreeSet<String> =
            self.attributes.iter().map(|a| a.field.clone()).collect();
        for attribute in &mut self.attributes {
            *attribute = attributes::reads_of_attribute(cel, attribute, &fields)?;
        }
        for section in self.packs.iter_mut().flat_map(|p| &mut p.sections) {
            for rule in &mut section.rules {
                *rule = attributes::reads_of_rule(cel, rule.clone(), &fields)?;
            }
        }
        Ok(())
    }

    /// The packs, in id order.
    pub fn packs(&self) -> &[Pack] {
        &self.packs
    }

    /// The projects `extends` can name: the standard ones of every pack, then
    /// the `Project` documents of the layer.
    pub fn projects(&self) -> &Projects {
        &self.shareable
    }

    /// The text of a rule file: a `Rule` document in YAML that starts
    /// with the schema comment editors use.
    pub fn rule_text(rule: &Rule) -> String {
        let resource = rule.clone().into_resource();
        format!(
            "{}{}",
            header(<RuleSpec as Spec>::KIND, SCHEMA_URL_BASE),
            to_yaml(&resource)
        )
    }

    /// Whether `name` can be the file name of a local layer file: it starts
    /// with a lowercase letter or digit and goes on with lowercase letters,
    /// digits, `.`, `_` and `-`, and has no `..`. Slashes, backslashes and
    /// empty names never pass, so a name cannot leave the directory.
    pub fn local_name_ok(name: &str) -> bool {
        let mut chars = name.chars();
        chars
            .next()
            .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && chars.all(|c| {
                c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-')
            })
            && !name.contains("..")
    }

    /// Writes a local layer file `<dir>/<name>.yaml` atomically (see
    /// `write_atomic`). A name that fails `local_name_ok`, and a target that
    /// does not resolve to a file directly inside `dir`, are refused.
    pub fn write_local(dir: &Path, name: &str, text: &str) -> Result<(), Error> {
        if !Self::local_name_ok(name) {
            return Err(Error::invalid(
                name,
                "a local rule file name is lowercase letters, digits, `.`, `_` and `-`, without `..`",
            ));
        }
        fs::create_dir_all(dir).map_err(Error::io(dir))?;
        let path = dir.join(format!("{name}.yaml"));
        let inside = path
            .parent()
            .map(Path::canonicalize)
            .transpose()
            .map_err(Error::io(dir))?
            == Some(dir.canonicalize().map_err(Error::io(dir))?);
        if !inside {
            return Err(Error::invalid(name, "resolves outside the rules directory"));
        }
        Ok(write_atomic(&path, text)?)
    }

    /// Fails unless every ref of `sources.yaml` names a page of `docs` (keyed
    /// by its path under `docs/`, without `.md`) and a heading of that page.
    pub fn verify_sources(&self, docs: &BTreeMap<String, String>) -> Result<(), Error> {
        let headings: BTreeMap<&str, BTreeSet<String>> = docs
            .iter()
            .map(|(page, markdown)| (page.as_str(), sections(markdown)))
            .collect();
        let missing: BTreeSet<&str> = self
            .sources
            .iter()
            .map(|source| source.reference.as_str())
            .filter(|reference| {
                !reference.split_once('#').is_some_and(|(page, section)| {
                    headings
                        .get(page)
                        .is_some_and(|found| found.contains(section))
                })
            })
            .collect();
        if missing.is_empty() {
            return Ok(());
        }
        Err(Error::invalid(
            SOURCES_FILE,
            format!(
                "refs to a page or heading that is missing: {}",
                missing.into_iter().collect::<Vec<_>>().join(", ")
            ),
        ))
    }

    /// The `<page>#<heading>` that gives the reason for `section`: the first
    /// ref, among the source lines that cover one of its rules, whose heading
    /// is the section's title. Matching through the rules keeps a section
    /// from taking the page of another that has the same title.
    pub fn why(&self, section: &Section) -> Option<&str> {
        let heading = anchor(&section.title);
        self.sources
            .iter()
            .filter(|line| {
                line.rules
                    .iter()
                    .any(|id| section.rules.iter().any(|rule| rule.id() == id))
            })
            .map(|line| line.reference.as_str())
            .find(|reference| {
                reference
                    .split_once('#')
                    .is_some_and(|(_, at)| at == heading)
            })
    }

    /// Every rule in pack, section and file order.
    pub fn rules(&self) -> impl Iterator<Item = &Rule> {
        self.packs
            .iter()
            .flat_map(|p| &p.sections)
            .flat_map(|s| &s.rules)
    }

    /// The rule with this `<pack>/<name>` id.
    pub fn rule(&self, id: &str) -> Option<&Rule> {
        let [pack, section, rule] = *self.index.get(id)?;
        Some(&self.packs[pack].sections[section].rules[rule])
    }

    /// Identifies this set of rules: the hash of every rule's id and
    /// version, in catalog order.
    pub fn version(&self) -> &str {
        self.version.get_or_init(|| {
            let listing: String = self
                .rules()
                .map(|d| format!("{}:{}\n", d.id(), d.version()))
                .collect();
            hash::short(&listing, 8)
        })
    }
}

/// A layer with no files beneath it.
fn alone(_: &str) -> Option<&'static str> {
    None
}

#[cfg(test)]
mod tests;
