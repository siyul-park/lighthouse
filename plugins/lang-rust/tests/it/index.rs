//! Failure handling and layout rules of the provider that golden fixtures
//! cannot show: a broken file must be reported as a gap, never skipped.

use std::{
    fs,
    io::BufReader,
    path::Path,
    process::{Command, Stdio},
};

use lighthouse_protocol::{
    self as wire, FileRef, Fragment, Incomplete, IndexParams, IndexResult, Message, Source,
    UnitRef, read_message, write_message,
};
use tempfile::TempDir;

/// The references of a fragment one by one, each with the holder its group states.
pub(crate) fn placed(fragment: &Fragment) -> impl Iterator<Item = (&wire::Node, &wire::Reference)> {
    fragment
        .references
        .iter()
        .flat_map(|holder| holder.references.iter().map(move |r| (&holder.from, r)))
}

pub(crate) fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let full = dir.path().join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }
    dir
}

/// What one `index` request answered, its units together.
pub(crate) struct Answer {
    pub fragments: Vec<Fragment>,
    pub sources: Vec<Source>,
    pub notices: Vec<String>,
    pub incomplete: Vec<Incomplete>,
    pub reads: Vec<String>,
}

impl From<IndexResult> for Answer {
    fn from(result: IndexResult) -> Self {
        let mut answer = Self {
            fragments: Vec::new(),
            sources: Vec::new(),
            notices: result.notices,
            incomplete: result.incomplete,
            reads: Vec::new(),
        };
        for unit in result.units {
            answer.fragments.extend(unit.fragments);
            answer.sources.extend(unit.sources);
            answer.notices.extend(unit.notices);
            answer.incomplete.extend(unit.incomplete);
            answer.reads.extend(unit.reads);
        }
        answer
    }
}

fn index(dir: &Path, options: serde_json::Value) -> Answer {
    index_with_sources(dir, options, false)
}

pub(crate) fn index_with_sources(
    dir: &Path,
    options: serde_json::Value,
    source_ast: bool,
) -> Answer {
    let root = dir.canonicalize().unwrap();
    let mut paths = Vec::new();
    collect(&root, &root, &mut paths);
    paths.sort();
    let files = paths
        .iter()
        .map(|path| FileRef {
            path: path.clone(),
            hash: lighthouse_protocol::hash::sha256(fs::read(root.join(path)).unwrap()),
            source_ast,
            region: None,
        })
        .collect();
    let unit = UnitRef {
        id: ".".to_owned(),
        key: String::new(),
        files,
        imports: Default::default(),
    };
    exchange(&root, unit, paths, options)
}

/// One `index` request of the `unit` over the project at `root`, served by a
/// provider of its own.
pub(crate) fn exchange(
    root: &Path,
    unit: UnitRef,
    files: Vec<String>,
    options: serde_json::Value,
) -> Answer {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lang-rust"))
        .current_dir(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let params = IndexParams {
        project: wire::ProjectRef {
            root: root.to_string_lossy().into_owned(),
        },
        language: "rust".to_owned(),
        units: vec![unit],
        files,
        tests: Vec::new(),
        context: wire::Context {
            options: serde_json::from_value(options).unwrap(),
            overlays: None,
        },
    };
    let handshake = wire::InitializeParams {
        protocol_version: wire::VERSION.to_owned(),
        client_info: wire::Implementation {
            name: "test".to_owned(),
            version: "0".to_owned(),
        },
        workspace_folders: vec![wire::WorkspaceFolder::at(root).unwrap()],
    };
    let request = Message::request(1, wire::INITIALIZE, handshake).unwrap();
    write_message(&mut stdin, &request).unwrap();
    let reply = read_message(&mut stdout).unwrap().unwrap();
    reply
        .into_result::<wire::InitializeResult>()
        .unwrap()
        .unwrap();
    let request = Message::request(2, wire::INDEX, params).unwrap();
    write_message(&mut stdin, &request).unwrap();
    let reply = read_message(&mut stdout).unwrap().unwrap();
    let result = reply.into_result::<IndexResult>().unwrap().unwrap().into();
    write_message(
        &mut stdin,
        &Message::request(3, wire::SHUTDOWN, ()).unwrap(),
    )
    .unwrap();
    read_message(&mut stdout).unwrap().unwrap();
    write_message(&mut stdin, &Message::notification(wire::EXIT)).unwrap();
    assert_eq!(child.wait().unwrap().code(), Some(0));
    result
}

fn collect(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            let rel = path.strip_prefix(root).unwrap();
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

const MANIFEST: &str = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n";

fn reasons(result: &Answer) -> Vec<String> {
    result
        .incomplete
        .iter()
        .map(|i| format!("{}: {}", i.path.as_deref().unwrap_or("-"), i.reason))
        .collect()
}

#[test]
fn a_file_that_does_not_parse_is_a_gap_with_its_position_and_still_has_a_fragment() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod broken;\npub fn fine() {}\n"),
        ("src/broken.rs", "pub fn oops( {\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    let reasons = reasons(&result);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].starts_with("src/broken.rs: 1:"), "{reasons:?}");
    let paths: Vec<_> = result
        .fragments
        .iter()
        .map(|f| f.file.path.as_str())
        .collect();
    assert_eq!(paths, ["src/broken.rs", "src/lib.rs"]);
    assert_eq!(result.fragments[1].symbols.len(), 1);
}

#[test]
fn a_mod_without_a_file_is_a_gap_on_the_declaring_file() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "mod missing;\npub fn fine() {}\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    let reasons = reasons(&result);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(
        reasons[0].contains("src/lib.rs: `mod missing;` has no file"),
        "{reasons:?}"
    );
}

#[test]
fn a_file_no_crate_target_reaches_is_a_notice_not_a_gap() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub fn fine() {}\n"),
        ("src/orphan.rs", "pub fn lost() {}\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    assert!(
        result.notices.iter().any(|n| n.contains("src/orphan.rs")),
        "{:?}",
        result.notices
    );
    let orphan = result
        .fragments
        .iter()
        .find(|f| f.file.path == "src/orphan.rs")
        .unwrap();
    assert!(orphan.symbols.is_empty());
}

#[test]
fn statements_alone_are_no_rust_file_even_under_a_directory_named_as_regions_are() {
    let dir = project(&[(".lighthouse-snippets/demo/src/lib.rs", "let x = 1;\n")]);

    let answer = index(
        &dir.path().join(".lighthouse-snippets/demo"),
        serde_json::json!({}),
    );

    assert_eq!(answer.incomplete.len(), 1, "{:?}", answer.incomplete);
}

#[test]
fn an_orphan_beside_a_parse_error_is_a_gap_because_the_tree_may_be_cut_short() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "mod broken;\n"),
        ("src/broken.rs", "fn ( {\nmod inner;\n"),
        ("src/broken/inner.rs", "pub fn lost() {}\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    let reasons = reasons(&result);
    assert!(
        reasons
            .iter()
            .any(|r| r.starts_with("src/broken/inner.rs: not reached")),
        "{reasons:?}"
    );
}

#[test]
fn files_without_a_manifest_form_one_synthetic_package() {
    let dir = project(&[
        ("src/lib.rs", "mod util;\npub fn run() { util::help(); }\n"),
        ("src/util.rs", "pub fn help() {}\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    let lib = &result.fragments[0];
    assert_eq!(lib.symbols[0].id, "workspace::run#function");
    assert_eq!(placed(lib).count(), 1, "{:?}", lib.references);
}

#[test]
fn a_manifest_that_does_not_parse_is_a_gap_for_its_files() {
    let dir = project(&[
        ("Cargo.toml", "[package\n"),
        ("src/lib.rs", "pub fn a() {}\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    let reasons = reasons(&result);
    assert_eq!(reasons.len(), 1, "{reasons:?}");
    assert!(reasons[0].starts_with("src/lib.rs: "), "{reasons:?}");
}

#[test]
fn unknown_option_keys_are_rejected_as_a_gap() {
    let dir = project(&[("Cargo.toml", MANIFEST), ("src/lib.rs", "")]);
    let result = index(
        dir.path(),
        serde_json::json!({ "rust": { "cfg": ["test"] } }),
    );
    assert!(result.fragments.is_empty());
    assert!(result.incomplete[0].reason.contains("cfg"));
}

#[test]
fn testdata_and_hidden_directories_are_skipped_with_empty_fragments() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub fn a() {}\n"),
        ("testdata/bad.rs", "fn ( {"),
        (".hidden/bad.rs", "fn ( {"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    assert_eq!(result.fragments.len(), 3);
    assert!(
        result
            .fragments
            .iter()
            .filter(|f| f.file.path != "src/lib.rs")
            .all(|f| f.symbols.is_empty())
    );
}

#[test]
fn path_attributes_and_nested_inline_modules_find_their_files() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "mod a { #[path = \"x.rs\"] mod b; mod c; }\n#[path = \"../shared/s.rs\"]\nmod s;\n",
        ),
        ("src/a/x.rs", "pub fn in_b() {}\n"),
        ("src/a/c.rs", "pub fn in_c() {}\n"),
        ("shared/s.rs", "pub fn in_s() {}\n"),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    let ids: Vec<&str> = result
        .fragments
        .iter()
        .flat_map(|f| f.symbols.iter().map(|s| s.id.as_str()))
        .collect();
    assert_eq!(
        ids,
        [
            "demo/s::in_s#function",
            "demo/a/c::in_c#function",
            "demo/a/b::in_b#function"
        ]
    );
}

#[test]
fn columns_count_bytes_not_characters() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "pub const GREETING: &str = \"héllo\"; pub fn after() {}\n",
        ),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    let after = result.fragments[0]
        .symbols
        .iter()
        .find(|s| s.name == "after")
        .unwrap();
    let line = "pub const GREETING: &str = \"héllo\"; pub fn after() {}";
    let at = line.find("pub fn").unwrap() + 1;
    assert_eq!(after.span.start.col as usize, at);
    assert_eq!(after.span.end.col as usize, line.len() + 1);
}

#[test]
fn a_static_initializer_uses_what_it_names_and_enum_variants_are_variants() {
    let dir = project(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "pub enum Mode { Fast, Slow }\nfn run() {}\nstatic HANDLERS: &[fn()] = &[run];\n",
        ),
    ]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    let fragment = &result.fragments[0];
    let variants: Vec<&str> = fragment
        .symbols
        .iter()
        .filter(|s| s.kind == wire::SymbolKind::Variant)
        .map(|s| s.id.as_str())
        .collect();
    assert_eq!(
        variants,
        ["demo::Mode::Fast#variant", "demo::Mode::Slow#variant"]
    );
    let uses_run = placed(fragment).any(|(from, e)| {
        matches!(from, wire::Node::Symbol(from) if from == "demo::HANDLERS#var")
            && e.to == "demo::run#function"
    });
    assert!(uses_run, "{:?}", fragment.references);
}

#[test]
fn a_constructor_is_no_call_and_a_function_the_project_does_not_declare_is() {
    // A last segment in UpperCamelCase names a type or a variant (RFC 430):
    // `Some(1)`, `Point(1, 2)` and `Shape::Circle(1)` build values.
    let source = "pub struct Point(pub u32, pub u32);\n\
        pub enum Shape { Circle(u32) }\n\
        pub fn run(mut a: u32, mut b: u32) {\n\
        let _ = Some(1);\n\
        let _ = Point(1, 2);\n\
        let _ = Shape::Circle(1);\n\
        std::mem::swap(&mut a, &mut b);\n\
        }\n";
    let dir = project(&[("Cargo.toml", MANIFEST), ("src/lib.rs", source)]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);

    let calls: Vec<&str> = placed(&result.fragments[0])
        .filter(|(from, r)| {
            r.kind == wire::ReferenceKind::Call
                && matches!(from, wire::Node::Symbol(from) if from == "demo::run#function")
        })
        .map(|(_, r)| r.to.as_str())
        .collect();

    assert_eq!(calls, ["std::mem::swap"]);
}

#[test]
fn a_call_is_external_only_when_its_path_starts_outside_the_project() {
    let source = "use std::mem;\n\
        mod a {}\n\
        #[derive(Default)]\n\
        pub struct Point;\n\
        pub fn run(mut x: u32, mut y: u32) {\n\
        a::missing();\n\
        let _ = Point::default();\n\
        mem::swap(&mut x, &mut y);\n\
        serde::to_string();\n\
        let _ = <u32 as std::str::FromStr>::from_str(\"1\");\n\
        }\n";
    let dir = project(&[("Cargo.toml", MANIFEST), ("src/lib.rs", source)]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);

    let calls: Vec<(&str, wire::Resolution, bool)> = placed(&result.fragments[0])
        .filter(|(_, r)| r.kind == wire::ReferenceKind::Call)
        .map(|(_, r)| (r.to.as_str(), r.resolution, r.external))
        .collect();

    assert_eq!(
        calls,
        [
            ("a::missing", wire::Resolution::Unresolved, false),
            ("demo::Point::default", wire::Resolution::Unresolved, false),
            ("std::mem::swap", wire::Resolution::Syntactic, true),
            ("serde::to_string", wire::Resolution::Syntactic, true),
            ("from_str", wire::Resolution::Unresolved, false),
        ]
    );
}

#[test]
fn a_use_is_a_call_a_read_a_write_or_a_type_and_an_import_of_a_crate_is_external() {
    let source = "use std::fmt;\n\
        pub struct Counter { pub n: u32 }\n\
        pub static mut TOTAL: u32 = 0;\n\
        fn bump() {}\n\
        pub fn run(c: &mut Counter) {\n\
        \x20   bump();\n\
        \x20   c.n += 1;\n\
        \x20   let _ = c.n;\n\
        \x20   let _ = Counter { n: 0 };\n\
        }\n";
    let dir = project(&[("Cargo.toml", MANIFEST), ("src/lib.rs", source)]);
    let result = index(dir.path(), serde_json::json!({}));
    assert!(result.incomplete.is_empty(), "{:?}", result.incomplete);
    let found: Vec<(wire::ReferenceKind, &str)> = placed(&result.fragments[0])
        .filter(
            |(from, _)| matches!(from, wire::Node::Symbol(from) if from == "demo::run#function"),
        )
        .map(|(_, r)| (r.kind, r.to.as_str()))
        .collect();
    assert_eq!(
        found,
        [
            (wire::ReferenceKind::Call, "demo::bump#function"),
            (wire::ReferenceKind::Write, "demo::Counter::n#field"),
            (wire::ReferenceKind::Read, "demo::Counter::n#field"),
            (wire::ReferenceKind::Type, "demo::Counter#type"),
            (wire::ReferenceKind::Read, "demo::Counter::n#field"),
        ]
    );
    let (_, import) = placed(&result.fragments[0])
        .find(|(_, r)| r.kind == wire::ReferenceKind::Import)
        .unwrap();
    assert!(import.external, "std is no module of the project");
}

/// The `edition` attribute of each file of `result`, by path.
fn editions(result: &Answer) -> Vec<(String, String)> {
    let mut found: Vec<(String, String)> = result
        .fragments
        .iter()
        .map(|f| {
            (
                f.file.path.clone(),
                f.file
                    .attributes
                    .get("edition")
                    .and_then(|e| e.as_str())
                    .unwrap_or_default()
                    .to_owned(),
            )
        })
        .collect();
    found.sort();
    found
}

#[test]
fn every_file_states_the_edition_of_the_crate_that_holds_it() {
    let dir = project(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"a\", \"b\", \"c\"]\n[workspace.package]\nedition = \"2021\"\n",
        ),
        (
            "a/Cargo.toml",
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        ),
        ("a/src/lib.rs", "pub fn a() {}\n"),
        (
            "b/Cargo.toml",
            "[package]\nname = \"b\"\nversion = \"0.1.0\"\nedition.workspace = true\n",
        ),
        ("b/src/lib.rs", "pub fn b() {}\n"),
        (
            "c/Cargo.toml",
            "[package]\nname = \"c\"\nversion = \"0.1.0\"\n",
        ),
        ("c/src/lib.rs", "pub mod inner;\n"),
        ("c/src/inner.rs", "pub fn c() {}\n"),
        ("c/testdata/x.rs", "fn x() {}\n"),
    ]);

    let found = editions(&index(dir.path(), serde_json::json!({})));

    let want = [
        ("a/src/lib.rs", "2024"),
        ("b/src/lib.rs", "2021"),
        ("c/src/inner.rs", "2015"),
        ("c/src/lib.rs", "2015"),
        ("c/testdata/x.rs", "2015"),
    ];
    let want: Vec<(String, String)> = want
        .iter()
        .map(|(f, e)| ((*f).to_owned(), (*e).to_owned()))
        .collect();
    assert_eq!(found, want);
}

#[test]
fn a_root_package_can_inherit_the_workspace_edition_from_its_own_manifest() {
    let dir = project(&[
        (
            "Cargo.toml",
            "[package]
name = \"demo\"
version = \"0.1.0\"
edition.workspace = true
[workspace]
[workspace.package]
edition = \"2021\"
",
        ),
        ("src/lib.rs", "pub fn demo() {}\n"),
    ]);

    let result = index(dir.path(), serde_json::json!({}));

    assert!(reasons(&result).is_empty(), "{:?}", reasons(&result));
    assert_eq!(
        editions(&result),
        [("src/lib.rs".to_owned(), "2021".to_owned())]
    );
}

#[test]
fn a_file_no_package_holds_has_the_default_edition() {
    let dir = project(&[("lone.rs", "pub fn lone() {}\n")]);

    let found = editions(&index(dir.path(), serde_json::json!({})));

    assert_eq!(found, [("lone.rs".to_owned(), "2015".to_owned())]);
}

#[test]
fn an_inherited_edition_the_workspace_does_not_set_is_a_gap() {
    let dir = project(&[
        ("Cargo.toml", "[workspace]\nmembers = [\"a\"]\n"),
        (
            "a/Cargo.toml",
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition.workspace = true\n",
        ),
        ("a/src/lib.rs", "pub fn a() {}\n"),
    ]);

    let result = index(dir.path(), serde_json::json!({}));

    assert!(
        reasons(&result)
            .iter()
            .any(|r| r.contains("the workspace sets none")),
        "{:?}",
        reasons(&result)
    );
}

#[test]
fn the_workspace_above_the_project_that_decides_publish_is_read() {
    let dir = project(&[
        (
            "Cargo.toml",
            "[workspace]\nmembers = [\"inner\"]\n\n[workspace.package]\npublish = false\n",
        ),
        (
            "inner/Cargo.toml",
            "[package]\nname = \"inner\"\nversion = \"0.1.0\"\npublish.workspace = true\n",
        ),
        ("inner/src/lib.rs", "pub fn inner() {}\n"),
    ]);
    let outer = dir.path().canonicalize().unwrap().join("Cargo.toml");

    let result = index(&dir.path().join("inner"), serde_json::json!({}));

    assert_eq!(result.reads, [outer.to_string_lossy().into_owned()]);
}

#[test]
fn a_package_that_reads_nothing_above_itself_reads_nothing() {
    let dir = project(&[("Cargo.toml", MANIFEST), ("src/lib.rs", "pub fn a() {}\n")]);

    let result = index(dir.path(), serde_json::json!({}));

    assert!(result.reads.is_empty(), "{:?}", result.reads);
}

fn crate_files(root: &Path, prefixes: &[&str]) -> (Vec<String>, UnitRef) {
    let root = root.canonicalize().unwrap();
    let mut all = Vec::new();
    collect(&root, &root, &mut all);
    all.sort();
    let files = all
        .iter()
        .filter(|path| prefixes.iter().any(|prefix| path.starts_with(prefix)))
        .map(|path| FileRef {
            path: path.clone(),
            hash: lighthouse_protocol::hash::sha256(fs::read(root.join(path)).unwrap()),
            source_ast: false,
            region: None,
        })
        .collect();
    let unit = UnitRef {
        id: prefixes.join(","),
        key: String::new(),
        files,
        imports: Default::default(),
    };
    (all, unit)
}

#[test]
fn a_unit_is_analyzed_with_the_libraries_it_depends_on_and_no_other_crate() {
    let dir = project(&[
        (
            "app/Cargo.toml",
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\n[dependencies]\ncore = { path = \"../core\" }\n",
        ),
        (
            "app/src/lib.rs",
            "pub fn run() -> core::Model { core::build() }\n",
        ),
        ("app/src/orphan.rs", "pub fn lost() {}\n"),
        (
            "core/Cargo.toml",
            "[package]\nname = \"core\"\nversion = \"0.1.0\"\n",
        ),
        (
            "core/src/lib.rs",
            "pub struct Model;\npub fn build() -> Model { Model }\n",
        ),
        (
            "other/Cargo.toml",
            "[package]\nname = \"other\"\nversion = \"0.1.0\"\n",
        ),
        ("other/src/lib.rs", "mod broken;\n"),
        ("other/src/broken.rs", "fn ( {\n"),
    ]);
    let root = dir.path().canonicalize().unwrap();
    let (all, narrow) = crate_files(&root, &["app/"]);
    let narrow = exchange(&root, narrow, all.clone(), serde_json::json!({}));
    let (all, whole) = crate_files(&root, &["app/", "core/", "other/"]);
    let whole = exchange(&root, whole, all, serde_json::json!({}));

    let in_app = |answer: &Answer| -> Vec<Fragment> {
        answer
            .fragments
            .iter()
            .filter(|fragment| fragment.file.path.starts_with("app/"))
            .cloned()
            .collect()
    };
    assert_eq!(in_app(&narrow), in_app(&whole));
    assert_eq!(narrow.fragments.len(), 2);
    // `other` and the tests of `core` are not read, so their broken files cannot
    // make the orphan a gap.
    assert!(narrow.incomplete.is_empty(), "{:?}", narrow.incomplete);
    assert!(
        narrow
            .notices
            .iter()
            .any(|notice| notice.contains("app/src/orphan.rs")),
        "{:?}",
        narrow.notices
    );
}
