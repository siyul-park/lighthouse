//! The reference of the attribute registry, generated from it: one section
//! for each kind of node, one row for each field a rule may read of it.

use std::{collections::BTreeMap, fmt::Write};

use lighthouse_spec::{Attribute, AttributeSubject, Languages, Native, Observer};

use super::{NOTICE, render::cell};

/// What the columns mean.
const GLOSSARY: &str = "## Columns\n\n\
- **type**: `native` is observed by the host or a provider; `cel` is computed by a pack.\n\
- **value schema**: the JSON Schema of a native's value.\n\
- **languages**: the languages a native is observed in, or every one; the languages that compute a `cel` attribute differently, with their params. A native is absent on the subjects of any other language, and so is a `cel` attribute with no `value` for the language; a rule that reads an absent attribute is not applicable to the subject.\n\
- **capability**: what the provider must be able to do for the value to exist.\n\
- **citation**: where the meaning of the value comes from.\n\
- **version**: moves whenever the shape or extraction of a native does.\n\
- **defined by**: `host`, the plugin that declares it in its manifest, or the id of the attribute.\n";

/// One row of the page: a native or an attribute.
struct Row {
    field: String,
    kind: &'static str,
    schema: String,
    languages: String,
    capability: String,
    citation: String,
    version: String,
    defined_by: String,
    description: String,
}

/// The page of the natives and the attributes, by the kind of node.
pub fn attributes_markdown(natives: &[Native], attributes: &[Attribute]) -> String {
    let mut out = format!(
        "{NOTICE}\n\n# Attributes\n\n\
         A rule reads a field of a node, or of `request.file`; it is defined by a native, which \
         the host or a provider observes, or by an attribute, which a pack computes in CEL. A \
         field nothing defines is refused when the rule loads. A function has the fields of a \
         symbol, and a test those of a function. The version of a native moves whenever its \
         shape or extraction does, and is part of the revision of every check that reads it.\n\n"
    );
    let mut subjects: BTreeMap<AttributeSubject, Vec<Row>> = BTreeMap::new();
    for native in natives {
        subjects
            .entry(native.subject)
            .or_default()
            .push(row_of_native(native));
    }
    for attribute in attributes {
        subjects
            .entry(attribute.subject)
            .or_default()
            .push(row_of_attribute(attribute));
    }
    for (subject, mut rows) in subjects {
        rows.sort_by(|a, b| a.field.cmp(&b.field));
        let _ = write!(out, "## {}\n\n", subject.name());
        let _ = writeln!(
            out,
            "| field | type | value schema | languages | capability | citation | version | defined by |"
        );
        let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- | --- | --- |");
        for row in &rows {
            let _ = writeln!(
                out,
                "| `{}` | {} | {} | {} | {} | {} | {} | {} |",
                row.field,
                row.kind,
                row.schema,
                row.languages,
                row.capability,
                row.citation,
                row.version,
                row.defined_by
            );
        }
        out.push('\n');
        for row in &rows {
            let _ = writeln!(out, "- `{}`: {}", row.field, row.description);
        }
        out.push('\n');
    }
    out.push_str(GLOSSARY);
    out
}

fn row_of_native(native: &Native) -> Row {
    Row {
        field: native.field.clone(),
        kind: "native",
        schema: format!("`{}`", cell(&native.schema.to_string())),
        languages: match &native.languages {
            Languages::All => "all".to_owned(),
            Languages::Only(set) => set.iter().cloned().collect::<Vec<_>>().join(", "),
        },
        capability: native
            .capability
            .map_or_else(String::new, |c| c.to_string()),
        citation: cell(&native.citation),
        version: native.version.to_string(),
        defined_by: match &native.by {
            Observer::Host => "host".to_owned(),
            Observer::Provider(plugin) => plugin.clone(),
        },
        description: cell(&native.description),
    }
}

fn row_of_attribute(attribute: &Attribute) -> Row {
    let spec = attribute.spec();
    let params = spec.params.as_ref().map_or_else(String::new, |p| {
        p.properties
            .iter()
            .map(|(name, property)| format!("{name} = {}", property.default))
            .collect::<Vec<_>>()
            .join(", ")
    });
    let languages: Vec<&str> = spec.languages.keys().map(String::as_str).collect();
    let mut description = cell(&spec.description);
    if !params.is_empty() {
        let _ = write!(description, " Params: `{params}`.");
    }
    Row {
        field: spec.field.clone(),
        kind: "cel",
        schema: String::new(),
        languages: if languages.is_empty() {
            "all".to_owned()
        } else {
            languages.join(", ")
        },
        capability: String::new(),
        citation: String::new(),
        version: String::new(),
        defined_by: attribute.id().to_owned(),
        description,
    }
}
