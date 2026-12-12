//! The dense pack pages of the generated docs: an index per section, short
//! decisions as table rows, and a full entry only for decisions that need one.

use std::fmt::Write;

use lighthouse_model::squash;
use lighthouse_spec::{Attribute, Pack, Section};

use super::decision::{Density, NOTICE, cell, decision_markdown, is_row};

/// The page of `pack`, whose catalog lies in `catalog_dir` of the repository,
/// with the `attributes` its decisions read.
pub fn pack_markdown(pack: &Pack, attributes: &[&Attribute], catalog_dir: &str) -> String {
    let mut out = format!(
        "{NOTICE}\n\n# {}\n\n{}\n\n",
        pack.title,
        squash(&pack.intro)
    );
    for section in &pack.sections {
        section_markdown(&mut out, pack, section, catalog_dir);
    }
    if !attributes.is_empty() {
        attributes_markdown(&mut out, attributes);
    }
    out.truncate(out.trim_end().len());
    out.push('\n');
    out
}

/// One table per section: every decision with its check and fix, and the
/// requirement of the ones that need no entry of their own.
fn section_markdown(out: &mut String, pack: &Pack, section: &Section, catalog_dir: &str) {
    let _ = write!(
        out,
        "## {}\n\n{}\n\n",
        section.title,
        squash(&section.intro)
    );
    let _ = writeln!(out, "| id | title | check | fix | requirement |");
    let _ = writeln!(out, "| --- | --- | --- | --- | --- |");
    for decision in &section.decisions {
        out.push_str(&decision_markdown(decision, Density::Row));
    }
    out.push('\n');
    // A page lies in `docs/decisions/`, two directories below the root.
    let sources = format!("../../{catalog_dir}/{}/{}", pack.id, section.id);
    for decision in section.decisions.iter().filter(|d| !is_row(d)) {
        let density = Density::Entry {
            level: 3,
            sources: Some(&sources),
        };
        out.push_str(&decision_markdown(decision, density));
    }
}

/// The attributes of the pack: what each is a field of, and the params that
/// tune it.
fn attributes_markdown(out: &mut String, attributes: &[&Attribute]) {
    let _ = write!(
        out,
        "## Attributes\n\nValues the decisions of the pack read as fields of their subjects, evaluated once for each file.\n\n"
    );
    for attribute in attributes {
        let spec = attribute.spec();
        let _ = write!(
            out,
            "### `{}`\n\n`{}` of a {} · {}\n\n",
            attribute.id(),
            spec.field,
            spec.subject.name(),
            squash(&spec.description)
        );
        let Some(params) = spec.params.as_ref().filter(|p| !p.properties.is_empty()) else {
            continue;
        };
        let _ = writeln!(out, "| param | default | meaning |");
        let _ = writeln!(out, "| --- | --- | --- |");
        for (name, property) in &params.properties {
            let mut default = format!("`{}`", property.default);
            for (language, set) in &spec.languages {
                if let Some(value) = set.params.get(name) {
                    let _ = write!(default, "; {language}: `{value}`");
                }
            }
            let _ = writeln!(
                out,
                "| `{name}` | {default} | {} |",
                cell(&property.description)
            );
        }
        out.push('\n');
    }
}
