//! What Lighthouse generates from the catalog: the docs and the agent skill.

use crate::fixture::{project, session};

#[test]
fn pack_docs() {
    let dir = tempfile::tempdir().unwrap();
    let docs = lighthouse_session::pack_docs(dir.path()).unwrap();
    let dir = lighthouse_session::DOCS_DIR;
    assert!(docs.contains_key(&format!("{dir}/fix-operations.md")));
    let functions = &docs[&format!("{dir}/cel-functions.md")];
    assert!(functions.contains("upperAscii") || functions.len() > 100);
    // The registry of the fields a rule may read.
    let attributes = &docs[&format!("{dir}/attributes.md")];
    assert!(attributes.contains("## symbol"));
    assert!(attributes.contains("| `name_key` | native"), "{attributes}");
    // A page for each rule of the bundled catalog.
    assert!(
        docs.contains_key(&format!("{dir}/core/max-lines.md")),
        "{:?}",
        docs.keys()
    );
    assert!(docs.values().all(|page| !page.trim().is_empty()));
}

#[test]
fn skill_for() {
    let dir = project("warn");
    let session = session(dir.path());

    let text = lighthouse_session::skill_for(&session).unwrap();

    assert!(text.starts_with("---\nname: lighthouse\n"), "{text}");
    assert!(
        text.contains(lighthouse_session::SKILL_MARKER),
        "init --agent finds its own file by this line"
    );
    // The loop an agent follows is stated in it once, from the shared text.
    assert!(text.contains(lighthouse_session::AGENT_LOOP.lines().next().unwrap()));
    // The digest lists what the project checks, with the authored severity and fix.
    assert!(text.contains("## Active rules ("), "{text}");
    assert!(
        text.contains("- `local/short` (warn, fixable: unsafe) Notes are short"),
        "{text}"
    );
    assert!(text.contains("### local"), "{text}");
    // What the project does not check is not listed.
    assert!(!text.contains("core/max-lines"), "{text}");
    assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "{text:?}");
}
