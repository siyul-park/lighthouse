//! Catalogs written as files, the way tests build them: a pack `p` with one
//! section `s` and one rule `p/a`, and the documents around them.

use std::collections::BTreeMap;

use lighthouse_model::API_VERSION;

/// The spec of rule `p/a`, indented as it sits under `spec:`.
pub const SPEC: &str = "  title: A
  context: i
  scope: { subject: file }
  requirement: A MUST b.
";

/// What a checked rule adds to `SPEC`: an authored severity and evidence.
pub const CHECKED_SPEC: &str = "  severity: error
";

/// Catalog files keyed by `/`-separated path.
pub type Files = BTreeMap<String, String>;

/// A `Rule` document for `id`, with `spec` under `spec:` (already
/// indented by two spaces).
pub fn rule(id: &str, spec: &str) -> String {
    format!("apiVersion: {API_VERSION}\nkind: Rule\nmetadata:\n  name: {id}\nspec:\n{spec}")
}

/// A `Pack` document: each section with the rules it lists.
pub fn pack(id: &str, sections: &[(&str, &[&str])]) -> String {
    let mut out = format!(
        "apiVersion: {API_VERSION}\nkind: Pack\nmetadata:\n  name: {id}\nspec:\n  title: {}\n  intro: x\n  sections:{}\n",
        id.to_uppercase(),
        if sections.is_empty() { " []" } else { "" }
    );
    for (name, rules) in sections {
        out.push_str(&format!(
            "    - name: {name}\n      title: {}\n      intro: x\n      rules: [{}]\n",
            name.to_uppercase(),
            rules.join(", ")
        ));
    }
    out
}

/// `entries` as catalog files.
pub fn files(entries: &[(&str, String)]) -> Files {
    entries
        .iter()
        .map(|(path, text)| ((*path).to_owned(), text.clone()))
        .collect()
}

/// Pack `p`, section `s`, rule `p/a`.
pub fn base() -> Files {
    files(&[
        ("p/pack.yaml", pack("p", &[("s", &["a"])])),
        ("p/s/a.yaml", rule("p/a", SPEC)),
    ])
}

/// `base` with `path` set to `text`.
pub fn with(path: &str, text: &str) -> Files {
    let mut files = base();
    files.insert(path.to_owned(), text.to_owned());
    files
}

/// `base` with rule `p/a` having `extra` after its spec lines; a `check:`
/// in `extra` brings an `error` severity and evidence with it.
pub fn rule_with(extra: &str) -> Files {
    let head = if extra.contains("  check:") {
        format!("{SPEC}{CHECKED_SPEC}")
    } else {
        SPEC.to_owned()
    };
    with("p/s/a.yaml", &rule("p/a", &format!("{head}{extra}")))
}
