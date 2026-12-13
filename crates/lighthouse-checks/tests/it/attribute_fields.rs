//! The fields of the bundled attributes are not fields of the model.

use std::{fs, path::Path};

fn sources(dir: &Path, out: &mut String) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push_str(&fs::read_to_string(&path).unwrap());
        }
    }
}

#[test]
fn no_bundled_attribute_field_is_a_field_the_builder_makes() {
    let mut builder = String::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src/builder"),
        &mut builder,
    );
    for attribute in lighthouse_test_support::bundled().attributes() {
        let field = &attribute.field;
        let literal = format!("\"{field}\"");
        assert!(
            !builder.contains(&literal),
            "`{}` is a field of the model: the builder writes {literal}",
            attribute.id()
        );
    }
}
