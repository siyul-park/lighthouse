//! The documents a project configures with `[[spec.docs]]`: each is a template
//! of the project rendered over its catalog and what the project says of it.

use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use lighthouse_report::docs::{Context, MAX_TEMPLATE_BYTES, Standing, render_source};
use lighthouse_spec::DocSpec;

use crate::{Result, Session, generated::standing};

/// Every document the project configures, by path relative to the root: its
/// template rendered over the packs it asks for. Nothing is written, so that
/// an error in one document stops them all.
pub fn configured_docs(session: &Session) -> Result<BTreeMap<PathBuf, String>> {
    let docs = session.config.docs();
    if docs.is_empty() {
        return Ok(BTreeMap::new());
    }
    let standing = Standing {
        params: params(session)?,
        ..standing(session)?
    };
    let mut rendered = BTreeMap::new();
    let mut files = BTreeMap::new();
    for (at, doc) in docs.iter().enumerate() {
        let text = render(session, &standing, at, doc)?;
        let file = contained(&session.root, &doc.path)?;
        if fs::symlink_metadata(session.root.join(&doc.path)).is_ok_and(|m| m.is_symlink()) {
            return Err(format!("`docs[{at}].path` `{}` is a link", doc.path).into());
        }
        if let Some(first) = files.insert(file, at) {
            return Err(format!(
                "`docs[{at}].path` `{}` is the file of `docs[{first}]`",
                doc.path
            )
            .into());
        }
        rendered.insert(PathBuf::from(&doc.path), text);
    }
    Ok(rendered)
}

/// `relative`, a path inside `root`, as it is on disk: the nearest part of it
/// that exists is resolved through its links, and one that leads outside the
/// root is refused. Call it before reading or writing the path.
pub fn contained(root: &Path, relative: &str) -> Result<PathBuf> {
    let canonical = root.canonicalize()?;
    let target = root.join(relative);
    let mut existing = target.as_path();
    let mut rest = Vec::new();
    while fs::symlink_metadata(existing).is_err() {
        let (Some(parent), Some(name)) = (existing.parent(), existing.file_name()) else {
            return Err(format!("{relative} is not under the project root").into());
        };
        rest.push(name);
        existing = parent;
    }
    let mut resolved = existing
        .canonicalize()
        .map_err(|e| format!("{relative}: {}", os_message(&e)))?;
    if !resolved.starts_with(&canonical) {
        return Err(format!("{relative} resolves outside the project root").into());
    }
    resolved.extend(rest.iter().rev());
    Ok(resolved)
}

fn render(session: &Session, standing: &Standing, at: usize, doc: &DocSpec) -> Result<String> {
    let catalog = &session.catalog;
    let packs: Vec<&str> = match &doc.packs {
        Some(asked) => {
            let known: Vec<&str> = catalog.packs().iter().map(|p| p.id.as_str()).collect();
            if let Some(unknown) = asked.iter().find(|id| !known.contains(&id.as_str())) {
                return Err(format!(
                    "`docs[{at}].packs`: unknown pack `{unknown}` (one of {})",
                    known.join(", ")
                )
                .into());
            }
            asked.iter().map(String::as_str).collect()
        }
        None => catalog
            .packs()
            .iter()
            .filter(|pack| {
                pack.sections
                    .iter()
                    .flat_map(|section| &section.rules)
                    .any(|rule| standing.checked.contains(rule.id()))
            })
            .map(|pack| pack.id.as_str())
            .collect(),
    };
    let template = contained(&session.root, &doc.template)?;
    if template.extension().is_none_or(|e| e != "j2") {
        let name = template
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        return Err(format!(
            "{}: resolves to `{name}`, which does not end in .j2",
            doc.template
        )
        .into());
    }
    let size = fs::metadata(&template)
        .map_err(|e| format!("{}: {}", doc.template, os_message(&e)))?
        .len();
    if size > MAX_TEMPLATE_BYTES as u64 {
        return Err(format!("{}: the template is larger than 64 KiB", doc.template).into());
    }
    let source = fs::read_to_string(&template)
        .map_err(|e| format!("{}: {}", doc.template, os_message(&e)))?;
    let context = Context::new(catalog, &packs, standing);
    Ok(render_source(&doc.template, &source, &context)?)
}

/// What the project sets for each rule and attribute, with the defaults
/// filled in; a param that is not declared is an error.
fn params(session: &Session) -> Result<BTreeMap<String, lighthouse_model::Options>> {
    let projects = session.catalog.projects();
    let mut resolved = BTreeMap::new();
    for (id, setting) in session.config.resolve(Path::new(""), "", projects)?.iter() {
        if let Some(rule) = session.catalog.rule(id) {
            resolved.insert(id.clone(), rule.resolve_options(&setting.params, None)?);
        }
    }
    let attributes = session
        .config
        .attribute_params(Path::new(""), "", projects)?;
    for (id, set) in attributes {
        if let Some(attribute) = session.catalog.attributes().iter().find(|a| a.id() == id) {
            resolved.insert(id, attribute.resolve_params(&set, None)?);
        }
    }
    Ok(resolved)
}

/// The text of an I/O error without the code the system appends.
fn os_message(error: &io::Error) -> String {
    let text = error.to_string();
    text.split(" (os error").next().unwrap_or(&text).to_owned()
}
