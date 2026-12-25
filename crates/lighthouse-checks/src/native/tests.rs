use std::{collections::BTreeSet, path::PathBuf};

use lighthouse_model::{
    Position, Span,
    ucm::{CodeModel, Comment, Fragment, Project},
};
use lighthouse_plugin::{Reads, Text, Workspace};
use lighthouse_spec::SubjectKind;

use super::host;
use crate::{builder::Over, eval::cel_var, indexes::Computed, library::Needs};

/// The fields the table names for `subject`.
fn table(subject: SubjectKind) -> BTreeSet<String> {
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
        language: "go".to_owned(),
        generated: false,
        test: false,
        attributes: Default::default(),
        ..Default::default()
    };
    file.attributes
        .insert("blocks".to_owned(), serde_json::json!([]));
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
    let indexes = Computed::new(&project);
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

    assert_eq!(emitted(builder.file(file, &text)), table(SubjectKind::File));
    assert_eq!(
        emitted(builder.comment(comment, "// a")),
        table(SubjectKind::Comment)
    );
}

/// A value of the runtime with its types named.
fn typed(value: &cel::Value) -> String {
    match value {
        cel::Value::Null => "null".to_owned(),
        cel::Value::Bool(b) => format!("bool {b}"),
        cel::Value::Int(i) => format!("int {i}"),
        cel::Value::UInt(u) => format!("uint {u}"),
        cel::Value::Float(f) => format!("double {f}"),
        cel::Value::String(s) => format!("string {s:?}"),
        cel::Value::List(items) => {
            format!(
                "[{}]",
                items.iter().map(typed).collect::<Vec<_>>().join(", ")
            )
        }
        cel::Value::Map(map) => {
            let mut entries: Vec<String> = map
                .map
                .iter()
                .map(|(key, value)| format!("{key}: {}", typed(value)))
                .collect();
            entries.sort();
            format!("{{{}}}", entries.join(", "))
        }
        other => panic!("{other:?}"),
    }
}

fn read(var: &dyn cel::common::value::Val) -> String {
    typed(&cel::Value::try_from(var).unwrap())
}

/// Every kind of JSON value is one type of the runtime: a whole number is an
/// `int`, and one above `i64` a `double`, never a `uint`.
#[test]
fn each_kind_of_json_value_is_the_same_value_of_the_runtime() {
    let value = serde_json::json!({
        "null": null,
        "bool": true,
        "int": -3,
        "whole": 7_u64,
        "huge": u64::MAX,
        "double": 1.5,
        "text": "a",
        "list": [1, [], "b"],
        "map": { "k": {} },
    });

    assert_eq!(
        read(cel_var(value).as_ref()),
        "{bool: bool true, double: double 1.5, huge: double 18446744073709552000, int: int -3, \
         list: [int 1, [], string \"b\"], map: {k: {}}, null: null, text: string \"a\", \
         whole: int 7}"
    );
}
