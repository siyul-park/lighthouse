//! `design/entrypoint`: the functions the language itself calls when a program
//! starts.

use lighthouse_model::ucm::SymbolKind;
use serde_json::json;

use crate::{function_attributes::flagged, support::World};

#[test]
fn the_language_calls_init_and_the_main_of_a_program() {
    let mut w = World::default();
    w.module("m", Some("m"), None);
    w.module("p", Some("main"), None);
    w.module_in("app[bin:app]", "rust");
    w.module_in("app[bin:app]/cli", "rust");
    w.func("m", "init", "m/init.ucm");
    w.func("m", "main", "m/main.ucm");
    w.func("m", "run", "m/run.ucm");
    w.func("p", "main", "p/main.ucm");
    w.func("app[bin:app]", "main", "app/main.ucm");
    w.func("app[bin:app]/cli", "main", "app/cli.ucm");
    let server = w.symbol("p", "Server", SymbolKind::Type, "p/server.ucm");
    w.member(&server, "init", SymbolKind::Method, "p/server.ucm");

    let found: Vec<String> = flagged(&w, "symbol", "object.entrypoint", &json!({}))
        .into_iter()
        .map(|(file, _)| file)
        .collect();

    assert_eq!(found, ["app/main.ucm", "m/init.ucm", "p/main.ucm"]);
}
