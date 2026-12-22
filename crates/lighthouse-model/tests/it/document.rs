use std::path::Path;

use lighthouse_model::{Document, Format, Position};

fn at(line: u32, col: u32) -> Position {
    Position { line, col }
}

const HEAD: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n";

#[test]
fn list_gives_the_place_each_yaml_document_names_itself() {
    let text = format!(
        "{HEAD}  name: a/one\n  uid: u1\n  labels:\n    lighthouse/pack: core\n---\n# another\n{HEAD}  name: a/two\nspec: {{}}\n---\napiVersion: v1\nkind: ConfigMap\nmetadata:\n  name: other\n"
    );

    let (found, errors) = Document::list(Format::Yaml, Path::new("d.yaml"), &text);

    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(found[0].file, Path::new("d.yaml"));
    let names: Vec<_> = found.iter().map(|d| (d.name.as_str(), d.at)).collect();
    assert_eq!(names, [("a/one", at(4, 9)), ("a/two", at(13, 9))]);
    assert_eq!(found[0].uid.as_deref(), Some("u1"));
    assert_eq!(found[0].labels["lighthouse/pack"], "core");
    assert_eq!(found[1].kind, "Rule");
}

#[test]
fn list_gives_the_place_of_a_name_in_metadata_written_on_one_line() {
    let text = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata: { name: a/one }\n";

    let (found, errors) = Document::list(Format::Yaml, Path::new("a.yaml"), text);

    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(found[0].at, at(3, 19));
}

#[test]
fn list_reads_toml_and_json_and_reports_the_part_that_does_not_parse() {
    let toml =
        "apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Pack\"\n[metadata]\nname = \"a/p\"\n";
    let (found, _) = Document::list(Format::Toml, Path::new("p.toml"), toml);
    assert_eq!(found[0].at, at(4, 8));

    let json = "{\n \"apiVersion\": \"lighthouse/v1alpha1\",\n \"kind\": \"Pack\",\n \"metadata\": {\n  \"name\": \"a/q\"\n }\n}";
    let (found, _) = Document::list(Format::Json, Path::new("q.json"), json);
    assert_eq!(found[0].at, at(5, 11));

    let broken = format!("{HEAD}  name: a/ok\n---\nkey: [unclosed\n");
    let (found, errors) = Document::list(Format::Yaml, Path::new("b.yaml"), &broken);
    assert_eq!(found.len(), 1);
    assert_eq!(errors.len(), 1);
}

const IDENTITY: &str = "apiVersion: lighthouse/v1alpha1\nkind: Rule\n";

/// The `name` of the `metadata` is the one placed, in whatever way the
/// mapping is written: not the same text in a label, in another key or in the
/// key itself.
#[test]
fn list_places_the_value_of_the_name_key_of_metadata_in_every_format() {
    let json = |metadata: &str| {
        format!(
            "{{\"apiVersion\": \"lighthouse/v1alpha1\", \"kind\": \"Rule\",\n \"metadata\": {metadata}}}"
        )
    };
    let toml = |metadata: &str| {
        format!("apiVersion = \"lighthouse/v1alpha1\"\nkind = \"Rule\"\n{metadata}\n")
    };
    let cases = [
        (
            Format::Yaml,
            format!("{IDENTITY}metadata: {{ labels: {{ name: a/one }}, name: a/one }}\n"),
            at(3, 44),
        ),
        (
            Format::Yaml,
            format!("{IDENTITY}metadata: {{ note: it's, name : a/one }}\n"),
            at(3, 32),
        ),
        (
            Format::Yaml,
            format!("{IDENTITY}metadata: {{\"name\": m}}\n"),
            at(3, 20),
        ),
        (
            Format::Yaml,
            format!("{IDENTITY}metadata:\n  name: m\n"),
            at(4, 9),
        ),
        (
            Format::Json,
            json("{\"labels\": {\"name\": \"a/one\"},\n  \"name\": \"a/one\"}"),
            at(3, 11),
        ),
        (
            Format::Toml,
            toml("metadata = { labels = { name = \"a/one\" }, name = \"a/one\" }"),
            at(3, 50),
        ),
        (
            Format::Toml,
            toml("[metadata]\nnamespace = \"a/one\"\nname = \"a/one\""),
            at(5, 8),
        ),
        (Format::Toml, toml("metadata.name = \"a/one\""), at(3, 17)),
        (Format::Toml, toml("metadata . name = \"a/one\""), at(3, 19)),
        (Format::Toml, toml("metadata.\"name\" = \"a/one\""), at(3, 19)),
        (
            Format::Yaml,
            format!("{IDENTITY}metadata: {{ note: 'it''s }}', name: a/one }}\n"),
            at(3, 36),
        ),
        (
            Format::Yaml,
            format!("{IDENTITY}metadata: {{ note: x=\"y, name: a/one }}\n"),
            at(3, 31),
        ),
        (
            Format::Yaml,
            format!("{IDENTITY}metadata: {{ note: né, name: a/one }}\n"),
            at(3, 30),
        ),
        (
            Format::Yaml,
            "# é\r\napiVersion: lighthouse/v1alpha1\r\nkind: Rule\r\nmetadata:\r\n  name: a/one\r\n"
                .to_owned(),
            at(5, 9),
        ),
        (
            Format::Json,
            json("{\"name\": \"a\\/one\",\n  \"note\": \"a/one\"}"),
            at(2, 23),
        ),
        (
            Format::Json,
            json("{\n\t\"note\": \"\\ud83d\\ude00 é\", \"name\": \"a/one\"}"),
            at(3, 37),
        ),
        (
            Format::Yaml,
            format!("# nothing\n--- # here\n{IDENTITY}metadata: {{ name: a/one }}\n"),
            at(5, 19),
        ),
        (
            Format::Json,
            format!("[{},\n{}]", "{\"metadata\": \"a/one\"}", json("{\"name\": \"a/one\"}")),
            at(3, 23),
        ),
        (
            Format::Toml,
            toml("  [metadata]\n  name = \"a/one\""),
            at(4, 10),
        ),
    ];
    for (format, text, place) in cases {
        let (found, errors) = Document::list(format, Path::new("d"), &text);
        assert!(errors.is_empty(), "{text}: {errors:?}");
        assert_eq!(found[0].at, place, "{text}");
    }
}
