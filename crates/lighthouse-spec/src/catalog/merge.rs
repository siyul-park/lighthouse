use std::collections::{BTreeMap, BTreeSet};

use lighthouse_model::Resource;

use crate::{Error, Example, ExampleFile, Pack, PackSpec, Rule, Section, SectionSpec, is_relative};

use super::{Beneath, LOCAL_PACK, load::Files};

/// Packs with their rules, in the order the packs list them. Every
/// rule is listed once, in the section of the pack its id names.
pub(super) fn assemble(
    files: (&Files, Beneath),
    packs: Vec<(String, Resource<PackSpec>)>,
    rules: Vec<(String, Rule)>,
) -> Result<Vec<Pack>, Error> {
    let mut waiting: BTreeMap<String, (String, Rule)> = BTreeMap::new();
    for (dir, rule) in rules {
        let id = rule.id().to_owned();
        if waiting.insert(id.clone(), (dir, rule)).is_some() {
            return Err(Error::invalid(&id, "defined twice"));
        }
    }
    let mut built = Vec::new();
    let mut seen_packs = BTreeSet::new();
    for (path, pack) in packs {
        let id = pack.metadata.name;
        if !seen_packs.insert(id.clone()) {
            return Err(Error::layout(
                &path,
                format!("pack `{id}` is defined twice"),
            ));
        }
        let mut sections = Vec::new();
        let mut names = BTreeSet::new();
        for SectionSpec {
            name,
            title,
            intro,
            rules: listed,
        } in pack.spec.sections
        {
            if !names.insert(name.clone()) {
                return Err(Error::layout(
                    &path,
                    format!("section `{name}` is listed twice"),
                ));
            }
            let mut members = Vec::new();
            for short in &listed {
                let full = format!("{id}/{short}");
                let (dir, rule) = waiting.remove(&full).ok_or_else(|| {
                    Error::layout(
                        &path,
                        format!("`{short}` is listed in section `{name}` but is not defined, or is listed twice"),
                    )
                })?;
                members.push(resolve_examples(files, &dir, rule)?);
            }
            sections.push(Section {
                id: name,
                title,
                intro,
                rules: members,
            });
        }
        built.push(Pack {
            id,
            title: pack.spec.title,
            intro: pack.spec.intro,
            sections,
        });
    }
    if let Some((id, (dir, rule))) = waiting.into_iter().next() {
        return Err(Error::layout(
            &dir,
            format!(
                "`{id}` is not listed in a section of its pack `{}`",
                rule.pack()
            ),
        ));
    }
    Ok(built)
}

/// A rule of the local layer is `local/<name>` and names no bundled rule.
pub(super) fn check_local(file: &str, id: &str) -> Result<(), Error> {
    if id
        .split_once('/')
        .is_none_or(|(pack, _)| pack != LOCAL_PACK)
    {
        return Err(Error::layout(
            file,
            format!("id is `{id}`, a local rule or attribute is `local/<name>`"),
        ));
    }
    Ok(())
}

pub(super) fn merge_sections(into: &mut Pack, from: &Pack) {
    for section in &from.sections {
        match into.sections.iter_mut().find(|s| s.id == section.id) {
            None => into.sections.push(section.clone()),
            Some(existing) => existing.rules.extend(section.rules.iter().cloned()),
        }
    }
}

pub(super) fn resolve_examples(
    files: (&Files, Beneath),
    dir: &str,
    rule: Rule,
) -> Result<Rule, Error> {
    let id = rule.id().to_owned();
    let mut resolved = Ok(());
    let rule = rule.map_spec(|mut spec| {
        match resolve_all(files, dir, &id, std::mem::take(&mut spec.examples)) {
            Ok(examples) => spec.examples = examples,
            Err(e) => resolved = Err(e),
        }
        spec
    });
    resolved.map(|()| rule)
}

fn resolve_all(
    files: (&Files, Beneath),
    dir: &str,
    id: &str,
    examples: Vec<Example>,
) -> Result<Vec<Example>, Error> {
    examples
        .into_iter()
        .map(|mut example| {
            example.files = resolve_files(files, dir, id, std::mem::take(&mut example.files))?;
            example.fixed = resolve_files(files, dir, id, std::mem::take(&mut example.fixed))?;
            Ok(example)
        })
        .collect()
}

/// Loads the text of the files that name a `source` in the catalog layer.
fn resolve_files(
    (files, beneath): (&Files, Beneath),
    dir: &str,
    id: &str,
    list: Vec<ExampleFile>,
) -> Result<Vec<ExampleFile>, Error> {
    let mut resolved = Vec::new();
    for file in list {
        let Some(source) = file.source() else {
            resolved.push(file);
            continue;
        };
        if !is_relative(source) {
            return Err(Error::invalid(
                id,
                format!("example source `{source}` escapes its directory"),
            ));
        }
        let key = if dir.is_empty() {
            source.to_owned()
        } else {
            format!("{dir}/{source}")
        };
        let text = files
            .get(&key)
            .map(String::as_str)
            .or_else(|| beneath(&key))
            .ok_or_else(|| {
                Error::invalid(id, format!("example source `{source}` does not exist"))
            })?;
        resolved.push(file.with_text(text.to_owned()));
    }
    Ok(resolved)
}
