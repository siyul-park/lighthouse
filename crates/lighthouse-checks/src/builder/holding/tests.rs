use std::path::{Path, PathBuf};

use lighthouse_model::{
    Position, Span,
    ucm::{Fragment, Model, Place, Project, Symbol, SymbolId, SymbolKind, TypeRef, Visibility},
};
use lighthouse_plugin::{Reads, Workspace};
use serde_json::Map;

use super::*;
use crate::{builder::Over, indexes::Computed, library::Needs};

/// The types of a ring in `file`: each holds the next `fields` after it.
fn ring(file: &str, module: &str, types: usize, fields: usize) -> Fragment {
    let symbol = |id: SymbolId, kind, name: &str, owner: Option<SymbolId>| Symbol {
        id,
        kind,
        visibility: Visibility::Public,
        owner,
        file: file.into(),
        name: name.to_owned(),
        role: None,
        optional: false,
        type_ref: None,
        embedded: false,
        implementation: false,
    };
    let name = |i: usize| format!("T{}", i % types);
    let mut symbols = Vec::new();
    for i in 0..types {
        let ty = SymbolId::new(module, &[], &name(i), SymbolKind::Type);
        symbols.push(symbol(ty.clone(), SymbolKind::Type, &name(i), None));
        for step in 1..=fields {
            let held = name(i + step);
            let id = SymbolId::new(module, &[name(i).as_str()], &held, SymbolKind::Field);
            let mut field = symbol(id, SymbolKind::Field, &held, Some(ty.clone()));
            let target = SymbolId::new(module, &[], &held, SymbolKind::Type);
            field.type_ref = Some(TypeRef {
                text: format!("*{held}"),
                symbol: Some(target.as_str().trim_end_matches("#type").to_owned()),
                exported: None,
            });
            symbols.push(field);
        }
    }
    let places = (1..)
        .zip(&symbols)
        .map(|(line, s)| {
            let at = Position { line, col: 1 };
            Place::new(s.id.clone(), Span { start: at, end: at })
        })
        .collect();
    Fragment {
        files: vec![lighthouse_model::ucm::File {
            path: PathBuf::from(file),
            lang: "go".to_owned(),
            generated: false,
            test: false,
            attributes: Default::default(),
        }],
        symbols,
        places,
        ..Fragment::default()
    }
}

#[test]
fn the_holding_graph_of_a_file_is_built_once_for_all_its_types() {
    const TYPES: usize = 200;
    let project = Project::merge([ring("a.go", "a", TYPES, 3), ring("b.go", "b", 2, 1)]);
    let ws = Workspace::new(".");
    let indexes = Computed::new(&project, &ws);
    let reads = Reads {
        fields: ["holders", "hold_cycle"].map(str::to_owned).into(),
        ..Reads::default()
    };
    let needs = Needs::reading_fields(&reads);
    let over = Over {
        model: &project,
        indexes: &indexes,
        ws: &ws,
    };
    let builder = Builder::over(over, &needs, "go");

    let mut cycles = Vec::new();
    let symbols = ["a.go", "b.go"]
        .into_iter()
        .flat_map(|file| project.symbols_in(Path::new(file)));
    for ty in symbols.filter(|s| s.kind == SymbolKind::Type) {
        let mut natives = Map::new();
        builder.holding_fields(&mut natives, ty, &needs);
        cycles.push(natives["hold_cycle"].as_array().map_or(0, Vec::len));
    }

    assert_eq!(builder.holding_builds.get(), 2, "one graph per file");
    assert_eq!(cycles.iter().filter(|&&n| n == TYPES).count(), TYPES);
    assert_eq!(cycles.iter().filter(|&&n| n == 2).count(), 2);
}
