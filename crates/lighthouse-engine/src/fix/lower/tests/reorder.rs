//! Lowering a reorder: the blocks out of order are moved, the others stay.

use super::*;

#[test]
fn reorder_moves_the_blocks_out_of_order() {
    let case = case(THREE, &[("a", 1, 1), ("b", 3, 3), ("c", 5, 5)], vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("c"), id("a"), id("b")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "fn c() {}\n\nfn a() {}\n\nfn b() {}\n"
    );
}

#[test]
fn reorder_leaves_the_inner_doc_of_a_file_at_its_head() {
    let text = "//! Module docs.\n\nfn b() {}\n\nfn a() {}\n";
    let case = case(text, &[("b", 3, 3), ("a", 5, 5)], vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("a"), id("b")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "//! Module docs.\n\nfn a() {}\n\nfn b() {}\n"
    );
}

#[test]
fn reorder_takes_the_comments_that_share_a_line_above_a_declaration() {
    let text = "fn a() {}\n\n/* one */ /* two */\nfn b() {}\n\nfn c() {}\n";
    let case = case(text, &[("a", 1, 1), ("b", 4, 4), ("c", 6, 6)], vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("a"), id("c"), id("b")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "fn a() {}\n\nfn c() {}\n\n/* one */ /* two */\nfn b() {}\n"
    );
}

#[test]
fn reorder_leaves_declarations_it_does_not_list_where_they_are() {
    let case = case(THREE, &[("a", 1, 1), ("b", 3, 3), ("c", 5, 5)], vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("c"), id("a")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "fn b() {}\n\nfn c() {}\n\nfn a() {}\n"
    );
}

const GROUPED: &str = "// modes\nconst (\n    a = 1\n    b = 2\n)\n\nfn c() {}\n\nfn d() {}\n";
const GROUPED_SYMBOLS: &[(&str, u32, u32)] = &[("a", 3, 3), ("b", 4, 4), ("c", 7, 7), ("d", 9, 9)];

#[test]
fn reorder_moves_a_parenthesized_declaration_whole_with_its_comment() {
    let case = case(GROUPED, GROUPED_SYMBOLS, vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("c"), id("a"), id("b"), id("d")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "fn c() {}\n\n// modes\nconst (\n    a = 1\n    b = 2\n)\n\nfn d() {}\n"
    );
}

fn reorder_grouped(order: &[&str]) -> EditOp {
    EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: order.iter().map(|name| id(name)).collect(),
    }
}

#[test]
fn reorder_moves_a_parenthesized_declaration_with_its_block_comment() {
    let text =
        "/* modes\n   of it */\nconst (\n    a = 1\n    b = 2\n)\n\nfn c() {}\n\nfn d() {}\n";
    let case = case(
        text,
        &[("a", 4, 4), ("b", 5, 5), ("c", 8, 8), ("d", 10, 10)],
        vec![],
    );

    assert_eq!(
        case.run(&[reorder_grouped(&["c", "a", "b", "d"])]).unwrap(),
        "fn c() {}\n\n/* modes\n   of it */\nconst (\n    a = 1\n    b = 2\n)\n\nfn d() {}\n"
    );
}

#[test]
fn reorder_declines_specs_of_a_group_ordered_apart() {
    let case = case(GROUPED, GROUPED_SYMBOLS, vec![]);

    let why = case
        .run(&[reorder_grouped(&["b", "c", "a", "d"])])
        .unwrap_err();

    assert!(
        why.contains("`a` is ordered apart from `b`, the first of its grouped declaration"),
        "{why}"
    );
}

#[test]
fn reorder_declines_specs_of_a_group_ordered_against_the_file() {
    let case = case(GROUPED, GROUPED_SYMBOLS, vec![]);

    let why = case
        .run(&[reorder_grouped(&["c", "b", "a", "d"])])
        .unwrap_err();

    assert!(
        why.contains("`a` and `b` of one grouped declaration are ordered against their file order"),
        "{why}"
    );
}

#[test]
fn reorder_declines_a_group_with_a_spec_the_order_does_not_list() {
    let case = case(GROUPED, GROUPED_SYMBOLS, vec![]);

    let why = case.run(&[reorder_grouped(&["c", "a", "d"])]).unwrap_err();

    assert_eq!(
        why,
        "reorder: `b` of a grouped declaration is not ordered; it stays in place"
    );
}

#[test]
fn reorder_sorts_each_block_on_its_own() {
    let text = "fn b() {}\n\nimpl X {\n    fn d() {}\n\n    fn c() {}\n}\n\nfn a() {}\n";
    let case = case(
        text,
        &[("b", 1, 1), ("d", 4, 4), ("c", 6, 6), ("a", 9, 9)],
        vec![],
    );
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("a"), id("b"), id("c"), id("d")],
    };

    let sorted = case.run(&[op]).unwrap();

    assert_eq!(
        sorted,
        "impl X {\n    fn c() {}\n\n    fn d() {}\n}\n\nfn a() {}\n\nfn b() {}\n"
    );
}

#[test]
fn reorder_keeps_a_section_comment_with_the_declaration_it_stays_before() {
    let text = "fn a() {}\n\n// DML\n\nfn b() {}\n\nfn c() {}\n";
    let case = case(text, &[("a", 1, 1), ("b", 5, 5), ("c", 7, 7)], vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("b"), id("c"), id("a")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "// DML\n\nfn b() {}\n\nfn c() {}\n\nfn a() {}\n"
    );
}

#[test]
fn reorder_carries_the_free_comment_above_a_declaration_it_moves() {
    let text = "fn a() {}\n\n// free\n\nfn b() {}\n\nfn c() {}\n";
    let case = case(text, &[("a", 1, 1), ("b", 5, 5), ("c", 7, 7)], vec![]);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("a"), id("c"), id("b")],
    };

    assert_eq!(
        case.run(&[op]).unwrap(),
        "fn a() {}\n\nfn c() {}\n\n// free\n\nfn b() {}\n"
    );
}

#[test]
fn reorder_puts_several_blocks_after_a_last_line_without_an_end_of_line() {
    let text = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n\nfn d() {}\n\nfn e() {}";
    let symbols = [
        ("a", 1, 1),
        ("b", 3, 3),
        ("c", 5, 5),
        ("d", 7, 7),
        ("e", 9, 9),
    ];
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: ["c", "d", "e", "a", "b"].map(id).to_vec(),
    };

    assert_eq!(
        case(text, &symbols, vec![]).run(&[op]).unwrap(),
        "fn c() {}\n\nfn d() {}\n\nfn e() {}\n\nfn a() {}\n\nfn b() {}"
    );
}

fn reorder(text: &str, symbols: &[(&str, u32, u32)], order: &[&str]) -> String {
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: order.iter().map(|name| id(name)).collect(),
    };
    case(text, symbols, vec![]).run(&[op]).unwrap()
}

#[test]
fn reorder_moves_the_block_of_a_members_type_with_the_members() {
    let text = "struct Row;\n\nimpl Row {\n    fn get() {}\n}\n\nconst LIMIT: u8 = 1;\n";

    let sorted = reorder(
        text,
        &[("Row", 1, 1), ("Row.get", 4, 4), ("LIMIT", 7, 7)],
        &["LIMIT", "Row", "Row.get"],
    );

    assert_eq!(
        sorted,
        "const LIMIT: u8 = 1;\n\nstruct Row;\n\nimpl Row {\n    fn get() {}\n}\n"
    );
}

#[test]
fn reorder_takes_the_whole_header_of_the_block_with_it() {
    let text = "struct Row;\n\n// Rows.\n#[cfg(any())]\nimpl<T> Get<[T; 2]> for Row\nwhere\n    T: Copy,\n{\n    fn get() {}\n}\n\nconst LIMIT: u8 = 1; // one\n";

    let sorted = reorder(
        text,
        &[("Row", 1, 1), ("Row.get", 9, 9), ("LIMIT", 12, 12)],
        &["LIMIT", "Row", "Row.get"],
    );

    assert_eq!(
        sorted,
        "const LIMIT: u8 = 1; // one\n\nstruct Row;\n\n// Rows.\n#[cfg(any())]\nimpl<T> Get<[T; 2]> for Row\nwhere\n    T: Copy,\n{\n    fn get() {}\n}\n"
    );
}

#[test]
fn reorder_sorts_the_members_of_a_block_it_moves() {
    let text =
        "impl Row {\n    fn b() {}\n\n    fn a() {}\n}\n\nconst X: u8 = 1;\n\nconst Y: u8 = 2;\n";

    let sorted = reorder(
        text,
        &[("Row.b", 2, 2), ("Row.a", 4, 4), ("X", 7, 7), ("Y", 9, 9)],
        &["X", "Y", "Row.a", "Row.b"],
    );

    assert_eq!(
        sorted,
        "const X: u8 = 1;\n\nconst Y: u8 = 2;\n\nimpl Row {\n    fn a() {}\n\n    fn b() {}\n}\n"
    );
}

/// The file after a reorder of `text` that must leave `held` where it is.
fn holding(text: &str, symbols: &[(&str, u32, u32)], held: &str, order: &[&str]) -> String {
    let case = case(text, symbols, vec![]);
    let overlays = Overlays::new();
    let sources = Sources::new(case.dir.path(), &case.project, &overlays);
    let held = [SymbolId::new("m", &[], held, SymbolKind::Function)];
    let complete = |_: &str| true;
    let lowerer = Lowerer::new(&case.project, &sources, &complete).holding(&held);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: order.iter().map(|name| id(name)).collect(),
    };
    let edits = lowerer.lower(&[op]).unwrap();
    apply(text, &edits.iter().collect::<Vec<_>>()).unwrap()
}

#[test]
fn blocks_whose_hidden_members_share_a_line_with_them_keep_their_order() {
    let text =
        "impl B {\n    fn x() {}\n    fn b() {} }\n\nimpl A {\n    fn y() {}\n    fn a() {} }\n";
    let symbols = [("B.x", 2, 2), ("B.b", 3, 3), ("A.y", 6, 6), ("A.a", 7, 7)];
    let mut case = case(text, &symbols, vec![]);
    let held = ["B.b", "A.a"].map(|n| SymbolId::new("m", &[], n, SymbolKind::Function));
    // A provider ends their extents before the brace that closes the block.
    let mut places = case.project.places.clone();
    for place in places.iter_mut().filter(|p| held.contains(&p.symbol)) {
        place.extent.as_mut().unwrap().end.col -= 2;
    }
    case.project = Project::merge([Fragment {
        files: case.project.files.clone(),
        symbols: case.project.symbols.clone(),
        places,
        ..Fragment::default()
    }]);
    let overlays = Overlays::new();
    let sources = Sources::new(case.dir.path(), &case.project, &overlays);
    let complete = |_: &str| true;
    let lowerer = Lowerer::new(&case.project, &sources, &complete).holding(&held);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("A.y"), id("B.x")],
    };

    assert!(lowerer.lower(&[op]).unwrap().is_empty());
}

#[test]
fn reorder_keeps_a_block_with_a_hidden_member_among_others() {
    let text = "impl Row {\n    fn get() {}\n\n    fn set() {}\n}\n\nconst B: u8 = 1;\n\nconst A: u8 = 2;\n";

    let sorted = holding(
        text,
        &[
            ("Row.get", 2, 2),
            ("Row.set", 4, 4),
            ("B", 7, 7),
            ("A", 9, 9),
        ],
        "Row.get",
        &["A", "B", "Row.get", "Row.set"],
    );

    // The others go around it.
    assert_eq!(
        sorted,
        "const A: u8 = 2;\n\nconst B: u8 = 1;\n\nimpl Row {\n    fn get() {}\n\n    fn set() {}\n}\n"
    );
}

#[test]
fn reorder_never_moves_a_type_past_the_block_it_keeps() {
    let text = "struct Row;\n\nimpl Row {\n    fn get() {}\n}\n\nconst LIMIT: u8 = 1;\n";

    let sorted = holding(
        text,
        &[("Row", 1, 1), ("Row.get", 4, 4), ("LIMIT", 7, 7)],
        "Row.get",
        &["LIMIT", "Row", "Row.get"],
    );

    assert_eq!(
        sorted,
        "const LIMIT: u8 = 1;\n\nstruct Row;\n\nimpl Row {\n    fn get() {}\n}\n"
    );
}

#[test]
fn reorder_leaves_a_container_alone_when_two_kept_blocks_are_out_of_order() {
    let text = "impl A {\n    fn a() {}\n}\n\nimpl B {\n    fn b() {}\n}\n";
    let case = case(text, &[("A.a", 2, 2), ("B.b", 6, 6)], vec![]);
    let overlays = Overlays::new();
    let sources = Sources::new(case.dir.path(), &case.project, &overlays);
    let held = ["A.a", "B.b"].map(|n| SymbolId::new("m", &[], n, SymbolKind::Function));
    let complete = |_: &str| true;
    let lowerer = Lowerer::new(&case.project, &sources, &complete).holding(&held);
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("B.b"), id("A.a")],
    };

    assert!(lowerer.lower(&[op]).unwrap().is_empty());
}

#[test]
fn reorder_keeps_the_block_of_members_it_leaves_where_they_are() {
    let text = "struct Row;\n\nimpl Row {\n    fn a() {}\n}\n\nimpl Row {\n    fn b() {}\n}\n\nconst LIMIT: u8 = 1;\n";

    // `b` is in a later block than `a` and is ordered before it, so it is left.
    let sorted = reorder(
        text,
        &[
            ("Row", 1, 1),
            ("Row.a", 4, 4),
            ("Row.b", 8, 8),
            ("LIMIT", 11, 11),
        ],
        &["LIMIT", "Row", "Row.b", "Row.a"],
    );

    assert!(
        sorted.starts_with("const LIMIT: u8 = 1;\n\nstruct Row;\n\nimpl Row {"),
        "{sorted}"
    );
}

fn run(ranks: &[usize]) -> Vec<usize> {
    heaviest_run(ranks, &vec![1; ranks.len()])
}

#[test]
fn the_run_that_stays_is_the_longest_in_order() {
    assert_eq!(run(&[]), Vec::<usize>::new());
    assert_eq!(run(&[0, 1, 2]), vec![0, 1, 2]);
    assert_eq!(run(&[3, 2, 1, 0]).len(), 1);
    assert_eq!(run(&[2, 0, 1, 4, 3, 5]).len(), 4);
}

#[test]
fn the_run_that_stays_is_the_one_with_the_most_text() {
    assert_eq!(heaviest_run(&[2, 0, 1], &[100, 1, 1]), vec![0]);
    assert_eq!(heaviest_run(&[2, 0, 1], &[1, 1, 1]), vec![1, 2]);
}

#[test]
fn a_run_of_a_hundred_thousand_ranks_is_found_at_once() {
    let ranks: Vec<usize> = (0..100_000).rev().collect();

    assert_eq!(run(&ranks).len(), 1);
}

#[test]
fn reorder_moves_adjacent_blocks_when_the_last_ends_the_file() {
    let text = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n\nfn d() {}\n\nfn e() {}\n";
    let symbols = [
        ("a", 1, 1),
        ("b", 3, 3),
        ("c", 5, 5),
        ("d", 7, 7),
        ("e", 9, 9),
    ];
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: ["d", "e", "a", "b", "c"].map(id).to_vec(),
    };

    let lowered = case(text, &symbols, vec![]).run(&[op]);

    assert_eq!(
        lowered.unwrap(),
        "fn d() {}\n\nfn e() {}\n\nfn a() {}\n\nfn b() {}\n\nfn c() {}\n"
    );
}

#[test]
fn reorder_moves_adjacent_blocks_when_the_last_has_no_line_end() {
    let text = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n\nfn d() {}\n\nfn e() {}";
    let symbols = [
        ("a", 1, 1),
        ("b", 3, 3),
        ("c", 5, 5),
        ("d", 7, 7),
        ("e", 9, 9),
    ];
    for (order, want) in [
        (
            ["d", "e", "a", "b", "c"],
            "fn d() {}\n\nfn e() {}\n\nfn a() {}\n\nfn b() {}\n\nfn c() {}",
        ),
        (
            ["e", "b", "c", "a", "d"],
            "fn e() {}\n\nfn b() {}\n\nfn c() {}\n\nfn a() {}\n\nfn d() {}",
        ),
        (
            ["b", "e", "a", "d", "c"],
            "fn b() {}\n\nfn e() {}\n\nfn a() {}\n\nfn d() {}\n\nfn c() {}",
        ),
    ] {
        let op = EditOp::Reorder {
            owner: Owner::File(FILE.into()),
            order: order.map(id).to_vec(),
        };

        let lowered = case(text, &symbols, vec![]).run(&[op]);

        assert_eq!(lowered.unwrap(), want, "{order:?}");
    }
}

#[test]
fn every_order_of_blocks_without_a_final_line_end_lowers_to_that_order() {
    let names = ["a", "b", "c", "d", "e", "f"];
    let text = "fn a() {}\n\nfn b() {}\n\nfn c() {}\n\nfn d() {}\n\nfn e() {}\n\nfn f() {}";
    let symbols: Vec<(&str, u32, u32)> = (0..6)
        .map(|n| (names[n], 2 * n as u32 + 1, 2 * n as u32 + 1))
        .collect();
    for n in 0..720usize {
        let mut pool = names.to_vec();
        let mut order = Vec::new();
        let mut rest = n;
        for i in (1..=6).rev() {
            let factorial: usize = (1..i).product();
            order.push(pool.remove(rest / factorial));
            rest %= factorial;
        }
        let want = order
            .iter()
            .map(|s| format!("fn {s}() {{}}"))
            .collect::<Vec<_>>()
            .join("\n\n");
        let op = EditOp::Reorder {
            owner: Owner::File(FILE.into()),
            order: order.iter().map(|s| id(s)).collect(),
        };

        let lowered = case(text, &symbols, vec![]).run(&[op]);

        assert_eq!(lowered.unwrap(), want, "{order:?}");
    }
}

/// A deterministic shuffle (xorshift), so that a failure repeats.
fn shuffled(n: usize, seed: u64) -> Vec<usize> {
    let mut state = seed | 1;
    let mut order: Vec<usize> = (0..n).collect();
    for at in (1..n).rev() {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        order.swap(at, usize::try_from(state % (at as u64 + 1)).unwrap());
    }
    order
}

#[test]
fn every_permutation_of_mixed_declarations_lowers_to_disjoint_edits_in_the_target_order() {
    for count in 2..=7 {
        for seed in 1..=150u64 {
            // Declaration `n` is one line when `n + seed` is even, else three.
            let mut text = String::new();
            let mut symbols = Vec::new();
            let mut bodies = Vec::new();
            let mut line = 1u32;
            for n in 0..count {
                let body = if (n as u64 + seed).is_multiple_of(2) {
                    format!("fn d{n}() {{}}\n")
                } else {
                    format!("fn d{n}() {{\n    x\n}}\n")
                };
                let lines = u32::try_from(body.lines().count()).unwrap();
                symbols.push((format!("d{n}"), line, line + lines - 1));
                line += lines + 1;
                text.push_str(&body);
                if n + 1 < count {
                    text.push('\n');
                }
                bodies.push(body);
            }
            let spans: Vec<(&str, u32, u32)> = symbols
                .iter()
                .map(|(n, a, b)| (n.as_str(), *a, *b))
                .collect();
            let target = shuffled(count, seed);
            let op = EditOp::Reorder {
                owner: Owner::File(FILE.into()),
                order: target.iter().map(|n| id(&format!("d{n}"))).collect(),
            };
            let want: Vec<&str> = target.iter().map(|&n| bodies[n].as_str()).collect();

            let got = case(&text, &spans, vec![])
                .run(&[op])
                .unwrap_or_else(|why| {
                    panic!("{count} declarations, seed {seed}, order {target:?}: {why}")
                });

            assert_eq!(got, want.join("\n"), "seed {seed}, order {target:?}");
        }
    }
}

const MARKED: &str = "struct Row;\n\n// Rows are marked.\nunsafe impl<T> Marker<T> for Row {}\n\nconst LIMIT: u8 = 1;\n";

#[test]
fn reorder_keeps_an_impl_without_listed_members_below_its_type() {
    let sorted = reorder(MARKED, &[("Row", 1, 1), ("LIMIT", 6, 6)], &["LIMIT", "Row"]);

    assert_eq!(
        sorted,
        "const LIMIT: u8 = 1;\n\nstruct Row;\n\n// Rows are marked.\nunsafe impl<T> Marker<T> for Row {}\n"
    );
}

#[test]
fn reorder_keeps_an_empty_impl_after_the_block_of_members_it_follows() {
    let text = "impl Row {\n    fn get() {}\n}\n\nimpl Marker for Row {}\n\nconst LIMIT: u8 = 1;\n";
    let sorted = reorder(
        text,
        &[("Row.get", 2, 2), ("LIMIT", 7, 7)],
        &["LIMIT", "Row.get"],
    );

    assert_eq!(
        sorted,
        "const LIMIT: u8 = 1;\n\nimpl Row {\n    fn get() {}\n}\n\nimpl Marker for Row {}\n"
    );
}

#[test]
fn reorder_does_not_take_a_function_that_names_the_type_after_impl() {
    let text = "struct Row;\n\nfn take(r: impl Into<Row>) {\n}\n\nconst LIMIT: u8 = 1;\n";
    let sorted = reorder(text, &[("Row", 1, 1), ("LIMIT", 6, 6)], &["LIMIT", "Row"]);

    assert_eq!(
        sorted,
        "fn take(r: impl Into<Row>) {\n}\n\nconst LIMIT: u8 = 1;\n\nstruct Row;\n"
    );
}

#[test]
fn reorder_keeps_a_type_with_the_impl_below_it_that_holds_a_hidden_member() {
    let text =
        "struct Row;\n\nimpl Row {\n    fn get() {}\n}\n\nconst B: u8 = 1;\n\nconst A: u8 = 2;\n";

    let symbols = [("Row", 1, 1), ("Row.get", 4, 4), ("B", 7, 7), ("A", 9, 9)];
    let op = EditOp::Reorder {
        owner: Owner::File(FILE.into()),
        order: vec![id("A"), id("B"), id("Row")],
    };
    let (sorted, left) = case(text, &symbols, vec![])
        .holding(&[op], &["Row.get"])
        .unwrap();

    assert_eq!(
        sorted,
        "struct Row;\n\nimpl Row {\n    fn get() {}\n}\n\nconst A: u8 = 2;\n\nconst B: u8 = 1;\n"
    );
    assert!(left.concat().contains("hidden"), "{left:?}");
}
