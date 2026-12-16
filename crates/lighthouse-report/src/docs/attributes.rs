//! The reference of the attribute registry, generated from it: one section
//! for each kind of node, one row for each field a rule may read of it.

use std::{collections::BTreeMap, fmt::Write};

use lighthouse_spec::{Attribute, AttributeSubject, Native, Observer};

use super::rule::{NOTICE, cell};

/// The page of the natives and the attributes, by the kind of node.
pub fn attributes_markdown(natives: &[Native], attributes: &[Attribute]) -> String {
    let mut out = format!(
        "{NOTICE}\n\n# Attributes\n\n\
         A rule reads a field of a node, or of `request.file`; it is defined by a native, which \
         the host or a provider observes, or by an attribute, which a pack computes in CEL. A \
         field nothing defines is refused when the rule loads. A symbol's fields are those of \
         functions and tests, and a function's those of tests. The version of a native \
         moves whenever its shape or extraction does, and is part of the revision of every check \
         that reads it.\n\n"
    );
    let mut subjects: BTreeMap<AttributeSubject, Vec<[String; 6]>> = BTreeMap::new();
    for native in natives {
        subjects.entry(native.subject).or_default().push([
            native.field.clone(),
            "native".to_owned(),
            cell(&native.schema.to_string()),
            native
                .capability
                .map_or_else(String::new, |c| c.to_string()),
            format!("{}; v{}", cell(&native.citation), native.version),
            format!("{} ({})", cell(&native.description), defined_by(native)),
        ]);
    }
    for attribute in attributes {
        let spec = attribute.spec();
        subjects.entry(spec.subject).or_default().push([
            spec.field.clone(),
            "cel".to_owned(),
            String::new(),
            String::new(),
            String::new(),
            format!("{} ({})", cell(&spec.description), attribute.id()),
        ]);
    }
    for (subject, mut rows) in subjects {
        rows.sort();
        let _ = write!(out, "## {}\n\n", subject.name());
        let _ = writeln!(
            out,
            "| field | type | value schema | capability | citation | description |"
        );
        let _ = writeln!(out, "| --- | --- | --- | --- | --- | --- |");
        for [field, kind, schema, capability, citation, description] in rows {
            let _ = writeln!(
                out,
                "| `{field}` | {kind} | {} | {capability} | {citation} | {description} |",
                if schema.is_empty() {
                    String::new()
                } else {
                    format!("`{schema}`")
                }
            );
        }
        out.push('\n');
    }
    out
}

/// What defines a field, as the page shows it.
fn defined_by(native: &Native) -> String {
    match &native.by {
        Observer::Host => "host".to_owned(),
        Observer::Provider(name) => format!("provider {name}"),
    }
}
