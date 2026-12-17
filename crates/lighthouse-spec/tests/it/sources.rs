use std::{collections::BTreeMap, fs, path::PathBuf};

use lighthouse_spec::{Catalog, anchor};

const PAGES: [&str; 4] = [
    "principles/design",
    "principles/testing",
    "principles/refactoring",
    "workflow",
];

fn pages() -> BTreeMap<String, String> {
    let docs = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    PAGES
        .iter()
        .map(|page| {
            let text = fs::read_to_string(docs.join(format!("{page}.md"))).unwrap();
            ((*page).to_owned(), text)
        })
        .collect()
}

fn catalog_citing(reference: &str) -> Catalog {
    let sources = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: SourceMap\nmetadata:\n  name: sources\nspec:\n  sources:\n    - ref: {reference}\n      text: t\n      omitted: project-specific\n"
    );
    let files = BTreeMap::from([("sources.yaml".to_owned(), sources)]);
    Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap()
}

#[test]
fn catalog_verify_sources() {
    lighthouse_test_support::bundled()
        .verify_sources(&pages())
        .unwrap();

    let mut renamed = pages();
    let design = renamed.get_mut("principles/design").unwrap();
    *design = design.replace("## Naming", "## Names");
    let err = lighthouse_test_support::bundled()
        .verify_sources(&renamed)
        .unwrap_err()
        .to_string();
    assert!(err.contains("principles/design#naming"), "{err}");

    let page = BTreeMap::from([("p".to_owned(), "# P\n\n## Part one\n".to_owned())]);
    catalog_citing("p#part-one").verify_sources(&page).unwrap();
    for missing in ["p#part-two", "q#part-one"] {
        let err = catalog_citing(missing)
            .verify_sources(&page)
            .unwrap_err()
            .to_string();
        assert!(err.contains(missing), "{err}");
    }

    let fenced = BTreeMap::from([("p".to_owned(), "```\n## Part one\n```\n".to_owned())]);
    catalog_citing("p#part-one")
        .verify_sources(&fenced)
        .unwrap_err();

    let longer = "````\n```\n## Hidden\n````\n## Real\n".to_owned();
    let longer = BTreeMap::from([("p".to_owned(), longer)]);
    catalog_citing("p#real").verify_sources(&longer).unwrap();
    catalog_citing("p#hidden")
        .verify_sources(&longer)
        .unwrap_err();

    let apostrophe = BTreeMap::from([("p".to_owned(), "## Don't panic\n".to_owned())]);
    catalog_citing("p#dont-panic")
        .verify_sources(&apostrophe)
        .unwrap();
    catalog_citing("p#don-t-panic")
        .verify_sources(&apostrophe)
        .unwrap_err();
}

#[test]
fn every_section_of_the_design_and_testing_packs_has_its_principles() {
    let pages = pages();
    for pack in lighthouse_test_support::bundled()
        .packs()
        .iter()
        .filter(|pack| matches!(pack.id.as_str(), "design" | "testing"))
    {
        let page = &pages[&format!("principles/{}", pack.id)];
        let headings: Vec<_> = page.lines().filter_map(|l| l.strip_prefix("## ")).collect();
        for section in &pack.sections {
            assert!(
                headings.contains(&section.title.as_str()),
                "{}: no `## {}` in principles/{}.md",
                pack.id,
                section.title,
                pack.id
            );
        }
    }
}

#[test]
fn catalog_why() {
    let catalog = lighthouse_test_support::bundled();
    for pack in catalog
        .packs()
        .iter()
        .filter(|pack| matches!(pack.id.as_str(), "design" | "testing"))
    {
        for section in &pack.sections {
            assert_eq!(
                catalog.why(section),
                Some(format!("principles/{}#{}", pack.id, anchor(&section.title)).as_str()),
                "{}/{}",
                pack.id,
                section.id
            );
        }
    }
    // `core` has a section titled `Rule Names`, and `design` has `naming`:
    // matching through the rules keeps the one from finding the other's page.
    for pack in catalog.packs().iter().filter(|pack| pack.id == "core") {
        for section in &pack.sections {
            assert_eq!(catalog.why(section), None, "core/{}", section.id);
        }
    }
}

#[test]
fn section_titles_of_the_bundled_packs_are_unique() {
    let mut seen = std::collections::BTreeSet::new();
    for pack in lighthouse_test_support::bundled().packs() {
        for section in &pack.sections {
            assert!(
                seen.insert(&section.title),
                "`{}` titles two sections: a guide would repeat its heading",
                section.title
            );
        }
    }
}

#[test]
fn principles_and_workflow_state_no_requirement() {
    for (page, text) in pages() {
        let keyword = text
            .split(|c: char| !c.is_ascii_alphanumeric())
            .find(|word| matches!(*word, "MUST" | "SHOULD" | "MAY"));
        assert_eq!(keyword, None, "{page} states a requirement");
    }
}

#[test]
fn anchor_is_what_github_renders_for_a_heading() {
    for (title, want) in [
        ("Types and APIs", "types-and-apis"),
        ("Don't panic", "dont-panic"),
        (" F.I.R.S.T ", "first"),
        ("Snake_case - and more", "snake_case---and-more"),
    ] {
        assert_eq!(anchor(title), want, "{title}");
    }
}
