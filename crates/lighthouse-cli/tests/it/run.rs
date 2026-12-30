//! Running a command and a tool in process, against a project file the
//! caller names. The project root is the context's directory, which holds no
//! rules of its own.

use lighthouse_session::environment::User;
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};

use clap::FromArgMatches;
use lighthouse_cli::surface::{
    Action, Context,
    args::CheckArgs,
    commands::command,
    reply::Body,
    tools::{input, tools},
};
use lighthouse_session::{Session, Warm};
use serde_json::{Value, json};

/// A context over a project that enables the `core` pack, and its directory.
fn core_project() -> (tempfile::TempDir, Context) {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("lighthouse.toml");
    std::fs::write(&config, lighthouse_test_support::project("plugins = []\n")).unwrap();
    let ctx = Context {
        user: User::default(),
        warm: Arc::new(Mutex::new(Warm::new(User::default()))),
        ..Context::person(dir.path().to_owned(), Some(config))
    };
    (dir, ctx)
}

#[test]
fn run() {
    let (_dir, ctx) = core_project();
    let matches = command()
        .clone()
        .try_get_matches_from(["rule", "list", "--format", "json"])
        .unwrap();
    let action = Action::from_arg_matches(&matches).unwrap();
    let reply = lighthouse_cli::surface::run(&ctx, &action).unwrap();
    assert_eq!(reply.code, 0);
    assert!(matches!(&reply.body, Body::Json(value) if value["rules"].is_array()));
}

#[test]
fn tool_open_world() {
    let dir = tempfile::tempdir().unwrap();
    let session = Session::bare(PathBuf::from(dir.path()), &User::default(), None).unwrap();
    for tool in tools() {
        assert!(
            !tool.open_world(&session),
            "{}: no remote model is bound in a bare project",
            tool.name
        );
    }
}

#[test]
fn schema() {
    let schema = input::<CheckArgs>();
    assert_eq!(schema["type"], "object");
    assert!(schema.get("$schema").is_none() && schema.get("title").is_none());
    assert!(schema["properties"]["paths"].is_object());
}

#[test]
fn call() {
    let (_dir, ctx) = core_project();
    assert!(
        lighthouse_cli::surface::tools::call(&ctx, "nope", json!({})).is_none(),
        "no such tool"
    );
    let reply = lighthouse_cli::surface::tools::call(&ctx, "rule_list", Value::Null)
        .unwrap()
        .unwrap();
    assert!(
        matches!(reply.body, Body::Json(Value::Object(_))),
        "{reply:?}"
    );
    let error = lighthouse_cli::surface::tools::call(&ctx, "rule_list", json!({"nope": 1}))
        .unwrap()
        .unwrap_err();
    assert!(
        error.to_string().contains("unknown field `nope`"),
        "{error}"
    );
}
