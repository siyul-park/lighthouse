//! A YAML alias under an injection: the text is the anchor's, so it is checked
//! there, once.

use crate::support::{json, lighthouse, project, write};

#[test]
fn an_alias_to_a_scalar_is_no_region_and_leaves_the_anchors() {
    let config = format!(
        "plugins = [{}, {}]\nextends = [\"design/recommended\"]\ninjections = [{{ id = \"code\", files = [\"*.yaml\"], select = \"$.documents[0]['plain','again','block','more']\", language = \"go\" }}]\n",
        lighthouse_test_support::entry(&lighthouse_test_support::lang_go()),
        lighthouse_test_support::entry(&lighthouse_test_support::lang_yaml()),
    );
    let code = "plain: &plain \"package p; func Plain() {}\"\nagain: *plain\nblock: &block |\n  package q\n\n  func Block() {}\nmore: *block\n";
    let dir = project(&config, &[("code.yaml", code)]);
    write(&dir, "go.mod", "module example.com/demo\n\ngo 1.26\n");

    let out = lighthouse(dir.path())
        .args(["check", "--no-store", "--rule", "design/exported-doc"])
        .args(["--format", "json", "--detail", "full"])
        .output()
        .unwrap();

    let found = json(&out);
    assert!(
        found["incomplete"].as_array().is_none_or(Vec::is_empty),
        "{found}"
    );
    let lines: Vec<_> = found["findings"]
        .as_array()
        .unwrap()
        .iter()
        .map(|finding| finding["location"]["line"].clone())
        .collect();
    assert_eq!(lines, [1, 6], "{found}");
}
