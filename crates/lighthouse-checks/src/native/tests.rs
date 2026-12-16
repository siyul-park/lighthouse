use std::{collections::BTreeSet, path::PathBuf};

use lighthouse_model::{
    Position, Span,
    ucm::{Comment, Fragment, Model, Project},
};
use lighthouse_plugin::{Reads, Text, Workspace};
use lighthouse_spec::AttributeSubject;

use super::host;
use crate::{builder::Over, indexes::Computed, library::Needs};

/// The fields the table names for `subject`.
fn table(subject: AttributeSubject) -> BTreeSet<String> {
    host()
        .into_iter()
        .filter(|native| native.subject == subject)
        .map(|native| native.field)
        .collect()
}

/// A Go file with one comment and the provider's values of a file.
fn project() -> Project {
    let at = Position { line: 1, col: 1 };
    let mut file = lighthouse_model::ucm::File {
        path: PathBuf::from("a.go"),
        lang: "go".to_owned(),
        generated: false,
        test: false,
        attributes: Default::default(),
        ..Default::default()
    };
    file.attributes
        .insert("blocks".to_owned(), serde_json::json!([]));
    file.attributes
        .insert("inline_bodies".to_owned(), serde_json::json!([]));
    file.attributes
        .insert("edition".to_owned(), serde_json::json!("2021"));
    Project::merge([Fragment {
        files: vec![file],
        comments: vec![Comment {
            file: PathBuf::from("a.go"),
            span: Span { start: at, end: at },
            text: "// a".to_owned(),
            attached_to: None,
        }],
        ..Fragment::default()
    }])
}

#[test]
fn the_builder_emits_exactly_the_table_for_a_file_and_a_comment() {
    let project = project();
    let ws = Workspace::new(".");
    let indexes = Computed::new(&project, &ws);
    let reads = Reads {
        dynamic: true,
        related: vec![lighthouse_plugin::Level {
            dynamic: true,
            ..Default::default()
        }],
        ..Reads::default()
    };
    let needs = Needs::reading_fields(&reads);
    let over = Over {
        model: &project,
        indexes: &indexes,
        ws: &ws,
    };
    let builder = crate::builder::Builder::over(over, &needs, "go");
    let file = project.file(std::path::Path::new("a.go")).unwrap();
    let text = Text::given("// a\n");

    let emitted = |value: serde_json::Value| -> BTreeSet<String> {
        value.as_object().unwrap().keys().cloned().collect()
    };
    let comment = project.comments_in(file.path.as_path()).next().unwrap();

    assert_eq!(
        emitted(builder.file(file, &text)),
        table(AttributeSubject::File)
    );
    assert_eq!(
        emitted(builder.comment(comment, "// a")),
        table(AttributeSubject::Comment)
    );
}
