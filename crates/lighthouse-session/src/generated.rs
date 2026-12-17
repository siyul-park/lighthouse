//! What Lighthouse generates from the catalog, the configuration and the
//! crates that define the kinds: the rule docs, the JSON Schema of every
//! kind of document and log record, and the agent skill.

use std::{collections::BTreeMap, path::Path};

use lighthouse_checks::Composition;
use lighthouse_model::{Schema, schema_file};
use lighthouse_report::docs::{
    BuiltIn, Context, DOCS_DIR, FunctionDoc, Standing, attributes_markdown, cel_functions_markdown,
    fix_operations_markdown, pages, render_builtin,
};

use crate::{Result, Session};

/// Every generated page by path under the docs directory: one per pack of the
/// bundled plugins and of the plugins found in `<root>/plugins`, and the fix
/// operations and the CEL functions.
pub fn pack_docs(root: &Path) -> Result<BTreeMap<String, String>> {
    let comp = crate::compose()?;
    let (catalog, homes, comp) = crate::project::repository_catalog(&comp, root)?;
    let mut pages = pages(&catalog, &|pack| {
        homes
            .get(pack)
            .cloned()
            .unwrap_or_else(|| format!("plugins/{pack}/rules"))
    });
    pages.insert(
        format!("{DOCS_DIR}/fix-operations.md"),
        fix_operations_markdown(),
    );
    pages.insert(
        format!("{DOCS_DIR}/attributes.md"),
        attributes_markdown(comp.cel().natives(), catalog.attributes()),
    );
    pages.insert(
        format!("{DOCS_DIR}/cel-functions.md"),
        cel_functions_markdown(&function_docs(&comp)),
    );
    Ok(pages)
}

/// Every kind with its schema, by kind name.
pub fn schemas() -> BTreeMap<&'static str, Schema> {
    [
        lighthouse_spec::descriptors(),
        vec![Schema::bare::<Context>()],
        lighthouse_rpc::descriptors(),
        lighthouse_store::descriptors(),
    ]
    .into_iter()
    .flatten()
    .map(|d| (d.kind, d))
    .collect()
}

/// The schema of the kind named `kind`, in any letter case.
pub fn schema_of(kind: &str) -> Option<Schema> {
    schemas()
        .into_values()
        .find(|d| d.kind.eq_ignore_ascii_case(kind) || schema_file(d.kind) == kind)
}

/// The text of `skills/lighthouse/SKILL.md` for the project: what Lighthouse
/// is for, the loop an agent follows, how to look rules up, and a digest (id,
/// title, authored severity) of the rules the project checks. The rule text
/// itself is never copied: the agent reads it from the MCP resources or
/// `lighthouse rule show`.
pub fn skill_for(session: &Session) -> Result<String> {
    let catalog = &session.catalog;
    let packs: Vec<&str> = catalog
        .packs()
        .iter()
        .map(|pack| pack.id.as_str())
        .collect();
    let context = Context::new(catalog, &packs, &|_| None, &standing(session)?);
    Ok(render_builtin(BuiltIn::Skill, &context))
}

/// What the project says of the rules of its catalog: the ones it checks,
/// and the ones it turned off and no override turns on.
pub(crate) fn standing(session: &Session) -> Result<Standing> {
    let checked = crate::active_rules(session)?;
    let resolved = session
        .config
        .resolve(Path::new(""), "", session.catalog.projects())?;
    let off = resolved
        .iter()
        .filter(|(id, rule)| rule.level.is_none() && !checked.contains(*id))
        .map(|(id, _)| id.clone())
        .collect();
    Ok(Standing {
        checked,
        off,
        ..Standing::default()
    })
}

/// The function catalog of the bundled CEL libraries, as the docs page shows it.
fn function_docs(comp: &Composition) -> Vec<FunctionDoc> {
    comp.functions()
        .iter()
        .map(|entry| FunctionDoc {
            library: entry.library.clone(),
            version: entry.version.clone(),
            name: entry.function.name.clone(),
            signatures: entry
                .function
                .to_string()
                .split("; ")
                .map(str::to_owned)
                .collect(),
            doc: entry.function.doc.clone(),
            example: entry.function.example.clone(),
            step: entry.function.precedence.step(),
        })
        .collect()
}
