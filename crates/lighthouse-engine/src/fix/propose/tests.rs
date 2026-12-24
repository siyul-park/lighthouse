use std::{collections::BTreeMap, path::PathBuf};

use lighthouse_model::ucm::File;

use super::gate_languages;

#[test]
fn a_fix_is_gated_by_the_host_language_for_the_overlay_and_the_analysis_language_for_what_it_needs()
{
    let mut file = File {
        path: PathBuf::from("doc.md"),
        language: "markdown".to_owned(),
        generated: false,
        test: false,
        attributes: BTreeMap::new(),
        ..Default::default()
    };
    assert_eq!(gate_languages(Some(&file)), ("markdown", "markdown"));

    file.analysis_language = Some("rust".to_owned());
    assert_eq!(gate_languages(Some(&file)), ("markdown", "rust"));
    assert_eq!(gate_languages(None), ("", ""));
}
