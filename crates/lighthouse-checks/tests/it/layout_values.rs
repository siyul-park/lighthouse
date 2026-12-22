//! The values `design/layout` computes, held across a rewrite of how it
//! computes them: a project that exercises every rank, group and block, read
//! through a copy of the bundled attribute.

use std::collections::BTreeMap;

use crate::support::{Subject, World};
use lighthouse_checks::Checks;
use lighthouse_model::ucm::{ReferenceKind, SymbolKind};
use lighthouse_spec::Catalog;
use serde_json::json;

const FIXTURE: &str = "tests/it/fixtures/layout_values.json";
const LAYOUT: &str = include_str!("../../../../plugins/design/rules/design/file-order/layout.yaml");
const COPY: &str = "local/layout";

/// The values of the lists of the layout, as one line each.
const READ: &str = "{{ [\
    request.file.copy.groups.join(','), request.file.copy.blocks, \
    request.file.copy.placed.map(s, s.id + '@' + string(s.pos) + ':' + s.kind + ':' + s.visibility + ':' + s.owner_key + ':' + string(s.constructor_named) + ':' + s.file_uses.join('+')).join(';'), \
    request.file.copy.placed_ids.join(','), \
    request.file.copy.placed_uses.map(r, r.map(v, string(v)).join('+')).join(';'), \
    request.file.copy.owners_of.join(','), \
    request.file.copy.block_ranks.map(v, string(v)).join(','), \
    request.file.copy.displays.join(','), \
    request.file.copy.places.map(v, string(v)).join(','), \
    request.file.copy.slots.map(r, r.map(v, string(v)).join('|')).join(';'), \
    request.file.copy.blank_ids.join(','), \
    request.file.copy.private_members.map(s, s.id + '>' + s.file_uses.join('+')).join(';'), \
    request.file.copy.private_ids.join(','), \
    request.file.copy.private_ranks.map(v, string(v)).join(',')].join('\\n') }}";

fn probe() -> (Catalog, Checks) {
    // `design/configures` reads the written result type of a language, so the
    // option of this world is named here.
    let attribute = LAYOUT
        .replace("s.configures", "(s.name == 'WithName' ? 'Alpha' : '')")
        .replace("name: design/layout", &format!("name: {COPY}"))
        .replace("field: layout", "field: copy");
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1\nkind: Rule\nmetadata:\n  name: local/probe\nspec:\n  title: Probe\n  context: A probe.\n  scope: {{ subject: symbol, tests: include }}\n  requirement: A probe MUST hold.\n  severity: error\n  check:\n    type: cel\n    select: function\n    where: object.name == 'Open'\n    message: \"{}\"\n  examples:\n    - name: bad\n      language: text\n      kind: invalid\n      files: [{{ path: a.txt, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: text\n      kind: valid\n      files: [{{ path: a.txt, body: x }}]\n",
        READ.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let files: BTreeMap<String, String> = [
        ("layout.yaml".to_owned(), attribute),
        ("probe.yaml".to_owned(), rule),
    ]
    .into();
    let local = Catalog::from_local(files, &lighthouse_test_support::cel()).unwrap();
    let comp = lighthouse_test_support::composition();
    // The bundled attributes the copy reads are of the merged catalog.
    let catalog = Catalog::overlay(lighthouse_test_support::bundled(), &local).unwrap();
    let checks = Checks::new(&comp, "local", &catalog).unwrap();
    (catalog, checks)
}

/// A file with types, owner blocks, constructors, option builders, hooks,
/// private helpers that call each other, a cycle and a blank variable.
fn world() -> World {
    let mut w = World::default();
    let file = "m/a.ucm";
    w.symbol("m", "Limit", SymbolKind::Const, file);
    w.symbol("m", "Default", SymbolKind::Var, file);
    w.symbol("m", "_", SymbolKind::Var, file);
    let alpha = w.symbol("m", "Alpha", SymbolKind::Type, file);
    let beta = w.symbol("m", "beta", SymbolKind::Type, file);
    w.private(&beta);
    let with = w.func("m", "WithName", file);
    let new_alpha = w.func("m", "NewAlpha", file);
    let new_beta = w.func("m", "newBeta", file);
    w.private(&new_beta);
    let run = w.member(&alpha, "Run", SymbolKind::Method, file);
    w.member(&alpha, "String", SymbolKind::Method, file);
    let step = w.member(&alpha, "step", SymbolKind::Method, file);
    w.private(&step);
    let one = w.member(&beta, "One", SymbolKind::Method, file);
    let open = w.func("m", "Open", file);
    let early = w.func("m", "early", file);
    w.private(&early);
    let helper = w.func("m", "helper", file);
    w.private(&helper);
    let second = w.func("m", "second", file);
    w.private(&second);
    let ping = w.func("m", "ping", file);
    w.private(&ping);
    let pong = w.func("m", "pong", file);
    w.private(&pong);
    let late = w.func("m", "late", file);
    w.private(&late);
    w.func("m", "init", file);
    for (from, to) in [
        (&open, &helper),
        (&helper, &second),
        (&run, &step),
        (&one, &second),
        (&ping, &pong),
        (&pong, &ping),
        (&new_alpha, &helper),
        (&with, &second),
        (&late, &early),
        (&late, &helper),
    ] {
        w.edge(ReferenceKind::Call, from, to);
    }
    w
}

/// The probe's message over `world` with the layout set to `params`.
fn lines(params: serde_json::Value) -> String {
    let mut w = world();
    w.attributes = Some(json!({ COPY: params }));
    let (catalog, checks) = probe();
    let subject = Subject {
        plugin: &checks,
        id: "local",
    };
    let found = w.diagnose_with(&catalog, &subject, "local/probe", json!({}));
    assert_eq!(found.len(), 1, "{found:?}");
    found[0].message.clone()
}

#[test]
fn the_layout_of_a_project_keeps_its_values() {
    let now = BTreeMap::from([
        ("default", lines(json!({}))),
        (
            "kind",
            lines(json!({
                "blocks": "kind",
                "groups": [
                    "public-type", "private-type", "const", "var", "init",
                    "public-function", "method", "private",
                ],
            })),
        ),
    ]);
    if std::env::var_os("UPDATE_LAYOUT_VALUES").is_some() {
        let text = serde_json::to_string_pretty(&now).unwrap() + "\n";
        std::fs::write(FIXTURE, text).unwrap();
        return;
    }
    let held: BTreeMap<String, String> =
        serde_json::from_str(&std::fs::read_to_string(FIXTURE).unwrap()).unwrap();
    for (name, lines) in &now {
        assert_eq!(Some(lines), held.get(*name), "{name}");
    }
}
