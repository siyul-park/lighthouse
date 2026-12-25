//! Golden conformance of language plugins: every case under
//! `tests/conformance/<language>/<case>` is a project plus the exact wire
//! output the plugin must produce for it, per option variant. Every result read
//! is held to the protocol schema (`support`). Regenerate with
//! `UPDATE_GOLDEN=1 cargo test -p lighthouse-rpc --test conformance` and read
//! the diff.
//!
//! One runner serves every language: a [`Lang`] says where the plugin comes
//! from, which files a case holds and how options are keyed.

use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

use crate::support::{Plugin, outside_schema};
use lighthouse_protocol::{self as wire, IndexParams};
use serde_json::{Value, json};

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// The golden cases, one directory per language.
fn conformance() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

struct Lang {
    id: &'static str,
    /// The suffixes of the files of a case that are indexed.
    exts: &'static [&'static str],
    min_cases: usize,
    plugin: fn() -> PathBuf,
    /// A file of `generated/project` and an options table the plugin rejects.
    probe: (&'static str, fn() -> Value),
    manifest_id: &'static str,
    globs: &'static [&'static str],
    test_globs: &'static [&'static str],
    capabilities: &'static [&'static str],
    /// The `comments` of the manifest: the line token, the block pair and
    /// the directive prefix.
    comments: (
        &'static str,
        Option<[&'static str; 2]>,
        Option<&'static str>,
    ),
}

const GO: Lang = Lang {
    id: "go",
    exts: &[".go"],
    min_cases: 19,
    plugin: lighthouse_test_support::lang_go,
    probe: ("plain.go", || json!({ "go": { "tagz": [] } })),
    manifest_id: "lang-go",
    globs: &["**/*.go"],
    test_globs: &["**/*_test.go"],
    capabilities: &[
        "semantic-references",
        "calls",
        "extent",
        "overlays",
        "source-ast",
    ],
    comments: ("//", Some(["/*", "*/"]), Some("//")),
};

const RUST: Lang = Lang {
    id: "rust",
    exts: &[".rs"],
    min_cases: 16,
    plugin: lighthouse_test_support::lang_rust,
    probe: ("src/plain.rs", || json!({ "rust": { "nope": 1 } })),
    manifest_id: "lang-rust",
    globs: &["**/*.rs"],
    test_globs: &["**/tests/**/*.rs", "**/tests.rs", "**/benches/**/*.rs"],
    capabilities: &["calls", "extent", "overlays", "source-ast"],
    comments: ("//", Some(["/*", "*/"]), None),
};

const TYPESCRIPT: Lang = Lang {
    id: "typescript",
    exts: &[".ts", ".tsx", ".mts", ".cts", ".js", ".jsx", ".mjs", ".cjs"],
    min_cases: 20,
    plugin: lighthouse_test_support::lang_typescript,
    probe: ("plain.ts", || json!({ "typescript": { "nope": 1 } })),
    manifest_id: "lang-typescript",
    globs: &["**/*.{ts,tsx,mts,cts,js,jsx,mjs,cjs}"],
    test_globs: &[
        "**/*.test.{ts,tsx,mts,cts,js,jsx,mjs,cjs}",
        "**/*.spec.{ts,tsx,mts,cts,js,jsx,mjs,cjs}",
        "**/__tests__/**",
    ],
    capabilities: &[
        "semantic-references",
        "calls",
        "extent",
        "overlays",
        "source-ast",
    ],
    comments: ("//", Some(["/*", "*/"]), None),
};

const PYTHON: Lang = Lang {
    id: "python",
    exts: &[".py", ".pyi"],
    min_cases: 20,
    plugin: lighthouse_test_support::lang_python,
    probe: ("plain.py", || json!({ "python": { "nope": 1 } })),
    manifest_id: "lang-python",
    globs: &["**/*.{py,pyi}"],
    test_globs: &[
        "**/test_*.py",
        "**/*_test.py",
        "**/conftest.py",
        "**/tests/**",
        "**/test/**",
    ],
    capabilities: &[
        "semantic-references",
        "calls",
        "extent",
        "overlays",
        "source-ast",
    ],
    comments: ("#", None, None),
};

const LANGS: [&Lang; 4] = [&GO, &RUST, &TYPESCRIPT, &PYTHON];

/// The cases every language runs under the same name; each language adds its
/// own beside them.
const SHARED: [&str; 9] = [
    "calls",
    "comments",
    "errors",
    "extents",
    "flow",
    "generated",
    "signatures",
    "tests",
    "visibility",
];

/// Cases a language does not run, and why: the reason a case is absent.
const NOT_APPLICABLE: [(&str, &str, &str); 3] = [
    (
        "events",
        "rust",
        "the provider reports no body events (`FunctionSummary.events`)",
    ),
    (
        "events",
        "typescript",
        "the provider reports no body events (`FunctionSummary.events`)",
    ),
    (
        "events",
        "python",
        "the provider reports no body events (`FunctionSummary.events`)",
    ),
];

#[test]
fn every_language_runs_the_shared_cases() {
    for lang in LANGS {
        let dir = conformance().join(lang.id);
        for case in SHARED {
            assert!(dir.join(case).is_dir(), "{} lacks the case {case}", lang.id);
        }
        for (case, language, reason) in NOT_APPLICABLE {
            if language == lang.id {
                assert!(!reason.is_empty(), "{language} {case} needs a reason");
                assert!(
                    !dir.join(case).exists(),
                    "{language} runs {case} and is listed as not applicable"
                );
            }
        }
    }
    // A case that is not applicable somewhere is run everywhere else.
    for (case, _, _) in NOT_APPLICABLE {
        for lang in LANGS {
            let listed = NOT_APPLICABLE
                .iter()
                .any(|(c, l, _)| *c == case && *l == lang.id);
            let present = conformance().join(lang.id).join(case).is_dir();
            assert!(listed != present, "{} and {case}", lang.id);
        }
    }
}

fn files(dir: &Path, base: &Path, suffixes: &[&str], out: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files(&path, base, suffixes, out);
        } else if suffixes
            .iter()
            .any(|suffix| path.to_string_lossy().ends_with(suffix))
        {
            let rel = path.strip_prefix(base).unwrap();
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
}

/// `options[.variant].json` next to `expected[.variant].json`; the default
/// variant runs without options when no `options.json` exists.
fn variants(case: &Path) -> Vec<(String, Value)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(case).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix("options") else {
            continue;
        };
        let Some(variant) = rest.strip_suffix(".json") else {
            continue;
        };
        let options = fs::read_to_string(case.join(&name)).unwrap();
        found.push((
            variant.trim_start_matches('.').to_owned(),
            serde_json::from_str(&options).unwrap(),
        ));
    }
    if !found.iter().any(|(variant, _)| variant.is_empty()) {
        found.push((String::new(), json!({})));
    }
    found.sort_by(|a, b| a.0.cmp(&b.0));
    found
}

fn pretty(value: &Value) -> String {
    let mut text = serde_json::to_string_pretty(value).unwrap();
    text.push('\n');
    text
}

fn index(
    plugin: &mut Plugin,
    root: &Path,
    language: &str,
    options: &Value,
    files: &[String],
) -> Value {
    index_overlaid(plugin, root, language, options, files, None)
}

fn index_overlaid(
    plugin: &mut Plugin,
    root: &Path,
    language: &str,
    options: &Value,
    files: &[String],
    overlays: Option<Vec<wire::Overlay>>,
) -> Value {
    let params = IndexParams {
        project: wire::ProjectRef {
            root: root.to_string_lossy().into_owned(),
        },
        units: vec![unit_of(files, "unused")],
        files: files.to_vec(),
        tests: tests_of(language, files),
        context: wire::Context {
            options: options
                .as_object()
                .unwrap()
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>(),
            overlays,
        },
    };
    // How long a provider took is not what it found.
    let mut result = plugin.call::<Value>(wire::INDEX, params);
    if let Some(object) = result.as_object_mut() {
        object.remove("timings");
    }
    serde_json::from_value::<wire::IndexResult>(result.clone())
        .unwrap_or_else(|e| panic!("{language} did not answer an index result: {e}"));
    together(result)
}

/// Those of `files` that the host takes for tests: the ones the globs of the
/// language match.
fn tests_of(language: &str, files: &[String]) -> Vec<String> {
    let lang = LANGS.iter().find(|lang| lang.id == language).unwrap();
    let globs = lighthouse_spec::glob_set(lang.test_globs).unwrap();
    files
        .iter()
        .filter(|file| globs.is_match(file.as_str()))
        .cloned()
        .collect()
}

/// One unit that holds `files`.
fn unit_of(files: &[String], digest: &str) -> wire::UnitRef {
    wire::UnitRef {
        id: ".".to_owned(),
        files: files
            .iter()
            .map(|path| wire::FileRef {
                path: path.clone(),
                digest: digest.to_owned(),
                source_ast: false,
                region: None,
            })
            .collect(),
    }
}

/// The answers of the units as one: their fragments, sources, notices and incomplete parts
/// after the run's own, the shape the goldens hold.
fn together(mut result: Value) -> Value {
    let units = result["units"].take();
    let mut out = json!({
        "fragments": [], "sources": [],
        "notices": result["notices"].take(), "incomplete": result["incomplete"].take(),
    });
    for unit in units.as_array().into_iter().flatten() {
        for key in ["fragments", "sources", "notices", "incomplete"] {
            let items = unit[key].as_array().into_iter().flatten().cloned();
            out[key].as_array_mut().unwrap().extend(items);
        }
    }
    out
}

#[test]
fn a_result_with_a_field_the_schema_lacks_is_outside_it() {
    let unit = |extra: &str| {
        let mut unit = json!({ "id": ".", "fragments": [] });
        unit[extra] = json!("x");
        json!({ "units": [unit] })
    };

    assert_eq!(outside_schema(wire::INDEX, &unit("api")), None);
    assert!(outside_schema(wire::INDEX, &unit("body")).is_some());
}

/// The places of `actual` whose calls break the contract: a place states either
/// its guesses (one `call` per candidate) or one `unresolved` call, never both.
fn calls_twice_at_a_place(actual: &Value) -> Vec<String> {
    let mut places: std::collections::BTreeMap<String, (usize, usize)> = Default::default();
    for fragment in actual["fragments"].as_array().into_iter().flatten() {
        for holder in fragment["references"].as_array().into_iter().flatten() {
            for reference in holder["references"].as_array().into_iter().flatten() {
                if reference["kind"] != "call" {
                    continue;
                }
                let place = format!(
                    "{} {} {}",
                    fragment["file"]["path"], holder["from"], reference["span"]
                );
                let counts = places.entry(place).or_default();
                match reference["resolution"] == "unresolved" {
                    true => counts.0 += 1,
                    false => counts.1 += 1,
                }
            }
        }
    }
    places
        .into_iter()
        .filter(|(_, (unresolved, others))| *unresolved > 1 || (*unresolved == 1 && *others > 0))
        .map(|(place, _)| format!("a call and an unresolved one at {place}"))
        .collect()
}

fn golden(lang: &Lang) {
    let dir = (lang.plugin)();
    let cases = conformance().join(lang.id);
    let update = env::var_os("UPDATE_GOLDEN").is_some();
    let mut names: Vec<_> = fs::read_dir(&cases)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    names.sort();
    assert!(
        names.len() >= lang.min_cases,
        "conformance cases went missing"
    );
    let mut failures = Vec::new();
    for case in names {
        let root = case.join("project").canonicalize().unwrap();
        let mut sources = Vec::new();
        files(&root, &root, lang.exts, &mut sources);
        for (variant, options) in variants(&case) {
            let mut plugin = Plugin::start(&dir, &root);
            plugin.initialize(&root);
            let actual = index(&mut plugin, &root, lang.id, &options, &sources);
            assert_eq!(plugin.finish(), Some(0));
            if case.file_name().is_some_and(|name| name == "calls") {
                failures.extend(calls_twice_at_a_place(&actual));
            }
            let name = if variant.is_empty() {
                "expected.json".to_owned()
            } else {
                format!("expected.{variant}.json")
            };
            let golden = case.join(&name);
            if update {
                fs::write(&golden, pretty(&actual)).unwrap();
            } else if fs::read_to_string(&golden).ok().as_deref() != Some(&pretty(&actual)) {
                failures.push(golden.display().to_string());
            }
        }
    }
    assert!(
        failures.is_empty(),
        "stale goldens (UPDATE_GOLDEN=1 to regenerate): {failures:#?}"
    );
}

#[test]
fn go_plugin_matches_the_golden_wire_output() {
    golden(&GO);
}

#[test]
fn rust_plugin_matches_the_golden_wire_output() {
    golden(&RUST);
}

#[test]
fn typescript_plugin_matches_the_golden_wire_output() {
    golden(&TYPESCRIPT);
}

#[test]
fn python_plugin_matches_the_golden_wire_output() {
    golden(&PYTHON);
}

#[test]
fn initialize_declares_the_language_and_checks_the_protocol_version() {
    for lang in LANGS {
        let dir = (lang.plugin)();
        let root = workspace();
        let mut plugin = Plugin::start(&dir, &root);
        let result = plugin.initialize(&root);
        assert_eq!(result.server_info.name, lang.manifest_id);
        assert_eq!(result.protocol_version, wire::VERSION);
        let declared = &result.capabilities.languages[0];
        assert_eq!(declared.id, lang.id);
        assert_eq!(declared.globs, lang.globs);
        assert_eq!(declared.conventions.test_globs, lang.test_globs);
        assert_eq!(declared.capabilities, lang.capabilities);
        let (line, block, directive) = lang.comments;
        assert_eq!(declared.comments.line_comment.as_deref(), Some(line));
        assert_eq!(
            declared.comments.block_comment,
            block.map(|[open, close]| [open.to_owned(), close.to_owned()])
        );
        assert_eq!(declared.comments.directive.as_deref(), directive);
        assert!(!declared.fallback);

        let stale = plugin.request(
            wire::INITIALIZE,
            json!({
                "protocolVersion": "9.9",
                "clientInfo": { "name": "x", "version": "0" },
                "workspaceFolders": [{ "uri": "file:///", "name": "" }]
            }),
        );
        let stale = stale.error.unwrap();
        assert_eq!(stale.code, -32803);
        assert!(stale.message.contains("protocol"));
        let unknown = plugin.request("nope", json!({}));
        assert_eq!(unknown.error.unwrap().code, -32601);
        assert_eq!(plugin.finish(), Some(0));
    }
}

#[test]
fn bad_options_are_reported_as_incomplete_and_the_plugin_keeps_serving() {
    for lang in LANGS {
        let dir = (lang.plugin)();
        let root = conformance()
            .join(lang.id)
            .join("generated/project")
            .canonicalize()
            .unwrap();
        let mut plugin = Plugin::start(&dir, &root);
        plugin.initialize(&root);
        let (file, bad_options) = lang.probe;
        let files = vec![file.to_owned()];
        let bad = index(&mut plugin, &root, lang.id, &bad_options(), &files);
        let reason = bad["incomplete"][0]["reason"].as_str().unwrap();
        let key = bad_options()[lang.id]
            .as_object()
            .unwrap()
            .keys()
            .next()
            .unwrap()
            .clone();
        assert!(reason.contains(&key), "{reason}");
        assert!(bad["fragments"].as_array().unwrap().is_empty());
        let good = index(&mut plugin, &root, lang.id, &json!({}), &files);
        assert_eq!(good["fragments"][0]["file"]["path"], file);
        assert_eq!(plugin.finish(), Some(0));
    }
}

#[test]
fn garbage_on_the_wire_is_answered_with_a_parse_error_and_ends_the_plugin() {
    for lang in LANGS {
        let dir = (lang.plugin)();
        let root = workspace();
        let mut plugin = Plugin::start(&dir, &root);
        plugin.raw("Content-Length: 2\r\n\r\n{]");
        let reply = plugin.read().unwrap();
        assert_eq!(reply.error.unwrap().code, -32700);
        assert!(plugin.read().is_none());
    }
}

#[test]
fn framing_survives_bodies_larger_than_one_read_and_mixed_case_headers() {
    for lang in LANGS {
        let dir = (lang.plugin)();
        let root = workspace();
        let mut plugin = Plugin::start(&dir, &root);
        let init = json!({
            "jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": { "protocolVersion": wire::VERSION,
                        "clientInfo": { "name": "t", "version": "0" },
                        "workspaceFolders": [wire::WorkspaceFolder::at(&root).unwrap()] }
        })
        .to_string();
        plugin.raw(&format!(
            "content-LENGTH:   {}\r\nContent-Type: x\r\n\r\n{init}",
            init.len()
        ));
        assert!(plugin.read().unwrap().error.is_none());
        // Requests and responses of several hundred KB: files that are not
        // there cost the plugin nothing but still produce an answer each.
        let files: Vec<String> = (0..6000)
            .map(|n| format!("absent/{n:0>40}{}", lang.exts[0]))
            .collect();
        let mut options = BTreeMap::new();
        options.insert("other".to_owned(), json!({ "blob": "x".repeat(300_000) }));
        let params = IndexParams {
            project: wire::ProjectRef {
                root: root.to_string_lossy().into_owned(),
            },
            units: vec![unit_of(&files, "0")],
            files: files.clone(),
            tests: Vec::new(),
            context: wire::Context {
                options,
                overlays: None,
            },
        };
        let result: wire::IndexResult = plugin.call(wire::INDEX, params);
        let fragments: usize = result
            .units
            .iter()
            .map(|unit| unit.fragments.len() + unit.incomplete.len())
            .sum();
        assert!(fragments + result.incomplete.len() >= files.len());
        assert!(serde_json::to_vec(&result).unwrap().len() > 500_000);
        assert_eq!(plugin.finish(), Some(0));
    }
}

/// An overlay stands in for the file: the provider indexes its text, never the
/// disk, and the file on disk is left as it was.
#[test]
fn overlays_replace_the_text_a_provider_reads() {
    for (lang, file, added, symbol) in [
        (
            &PYTHON,
            "extents.py",
            "\n\ndef added() -> int:\n    return 1\n",
            "::added#function",
        ),
        (
            &GO,
            "extents.go",
            "\nfunc Added() int { return 1 }\n",
            "::Added#function",
        ),
        (
            &RUST,
            "src/lib.rs",
            "\npub fn added() -> u8 {\n    1\n}\n",
            "::added#function",
        ),
    ] {
        let dir = (lang.plugin)();
        let root = conformance()
            .join(lang.id)
            .join("extents/project")
            .canonicalize()
            .unwrap();
        let on_disk = fs::read_to_string(root.join(file)).unwrap();
        let mut sources = Vec::new();
        files(&root, &root, lang.exts, &mut sources);
        let ids = |result: &Value| -> Vec<String> {
            result["fragments"]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|f| f["symbols"].as_array().unwrap().iter())
                .map(|s| s["id"].as_str().unwrap().to_owned())
                .collect()
        };
        let mut plugin = Plugin::start(&dir, &root);
        plugin.initialize(&root);

        let plain = index(&mut plugin, &root, lang.id, &json!({}), &sources);
        let overlaid = index_overlaid(
            &mut plugin,
            &root,
            lang.id,
            &json!({}),
            &sources,
            Some(vec![wire::Overlay {
                path: file.to_owned(),
                text: format!("{on_disk}{added}"),
            }]),
        );

        assert!(
            !ids(&plain).iter().any(|id| id.ends_with(symbol)),
            "{}",
            lang.id
        );
        assert!(
            ids(&overlaid).iter().any(|id| id.ends_with(symbol)),
            "{}",
            lang.id
        );
        assert!(
            overlaid["incomplete"].as_array().unwrap().is_empty(),
            "{overlaid}"
        );
        assert_eq!(fs::read_to_string(root.join(file)).unwrap(), on_disk);
        assert_eq!(plugin.finish(), Some(0));
    }
}

#[test]
fn every_native_a_plugin_declares_is_held_by_a_conformance_case() {
    for (plugin, language) in [("lang-go", "go"), ("lang-rust", "rust")] {
        let manifest = lighthouse_rpc::load(&workspace().join("plugins").join(plugin)).unwrap();
        let natives = manifest.resource.spec.natives(plugin).unwrap();
        assert!(!natives.is_empty(), "{plugin} declares no native");
        let goldens: String = walk(&conformance().join(language))
            .into_iter()
            .filter(|path| path.extension().is_some_and(|e| e == "json"))
            .map(|path| fs::read_to_string(path).unwrap())
            .collect();
        for native in natives {
            assert!(
                goldens.contains(&format!("\"{}\":", native.field)),
                "no {language} conformance case holds {}.{}",
                native.subject.name(),
                native.field
            );
        }
    }
}

/// The files under `dir`, at any depth.
fn walk(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .unwrap()
        .flat_map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(&path)
            } else {
                vec![path]
            }
        })
        .collect()
}

/// A file of a language that gives syntax trees, with strings a provider can get
/// wrong: an escape, line ends of two bytes, a part of a string no source
/// fixes and a broken expression behind an escape.
struct Strings {
    language: &'static str,
    file: (&'static str, &'static str),
    source: &'static str,
    /// The value of each string of the tree, in order, and what the host writes
    /// for each segment of its map: none for one the host writes as it is.
    texts: &'static [(&'static str, &'static [&'static str])],
    /// Expressions whose value no source fixes, or is no text: each one node,
    /// with its range alone.
    unfixed: &'static [&'static str],
}

const STRINGS: [Strings; 4] = [
    Strings {
        language: "go",
        file: ("go.mod", "module example.com/p\n\ngo 1.26\n"),
        source: "package p\r\n\r\nvar escaped = \"a\\\"b\\u96ea\"\r\n\r\nvar lines = `one\r\ntwo`\r\n\r\nvar joined = \"x\" + name\r\n\r\nvar broken = \"\\\"a\\\" + )\"\r\n\r\nvar name = \"n\"\r\n",
        texts: &[
            ("a\"b\u{96ea}", &["a", "\\\"", "b", "\\u96ea"]),
            ("one\ntwo", &["one", "\r\n", "two"]),
            ("x", &[]),
            ("\"a\" + )", &["\\\"", "a", "\\\"", " + )"]),
            ("n", &[]),
        ],
        unfixed: &["\"x\" + name"],
    },
    Strings {
        language: "rust",
        file: (
            "Cargo.toml",
            "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\npath = \"strings.rs\"\n",
        ),
        source: "\u{feff}/// A \"doc\".\r\npub const ESCAPED: &str = \"a\\\"b\\u{96ea}\";\r\n#[cfg(feature = \"m\")]\r\npub const LINES: &str = \"one\r\ntwo\";\r\npub const JOINED: &str = \"x\\\r\n    y\";\r\npub const RAW: &str = r#\"a\\n\r\nb\"#;\r\npub fn run() {\r\n    check!(\"\\\"a\\\" + )\");\r\n    other!(=> \"in tokens\");\r\n}\r\npub const BYTES: &[u8] = b\"\\xff\";\r\npub const NAME: &[u8] = b\"n\\x6d\";\r\n",
        texts: &[
            (" A \"doc\".", &[]),
            ("a\"b\u{96ea}", &["a", "\\\"", "b", "\\u{96ea}"]),
            ("m", &[]),
            ("one\ntwo", &["one", "\r\n", "two"]),
            ("xy", &["x", "y"]),
            ("a\\n\nb", &["a\\n", "\r\n", "b"]),
            ("\"a\" + )", &["\\\"", "a", "\\\"", " + )"]),
            ("in tokens", &[]),
            ("nm", &["n", "\\x6d"]),
        ],
        unfixed: &["b\"\\xff\""],
    },
    Strings {
        language: "typescript",
        file: ("tsconfig.json", "{}"),
        source: "\u{feff}// A comment.\r\nconst escaped = \"a\\\"b\\u96ea\";\r\nconst lines = `one\r\ntwo`;\r\nconst joined = \"x\\\r\ny\";\r\nconst pair = '\\uD83D\\uDE00!';\r\ncheck(\"\\\"a\\\" + )\");\r\nconst cooked = tag`n\\x6d`;\r\nconst raw = tag`\\u`;\r\nconst hole = `a ${name}`;\r\nconst sum = \"x\" + name;\r\nconst lone = \"\\ud800\";\r\n",
        texts: &[
            ("a\"b\u{96ea}", &["a", "\\\"", "b", "\\u96ea"]),
            ("one\ntwo", &["one", "\r\n", "two"]),
            ("xy", &["x", "y"]),
            ("\u{1f600}!", &["\\uD83D\\uDE00", "!"]),
            ("\"a\" + )", &["\\\"", "a", "\\\"", " + )"]),
            ("nm", &["n", "\\x6d"]),
            ("x", &[]),
        ],
        unfixed: &["`\\u`", "`a ${name}`", "\"x\" + name", "\"\\ud800\""],
    },
    Strings {
        language: "python",
        file: ("pyproject.toml", ""),
        source: "\u{feff}\"\"\"A \\\"doc\\\".\"\"\"\r\nESCAPED = \"a\\\"b\\u96ea\"\r\n\u{c}LINES = \"\"\"one\r\ntwo\"\"\"\r\nJOINED = (\"x\"  # between\r\n    'y')\r\nCONTINUED = \"x\\\r\ny\"\r\nRAW = r\"a\\d\"\r\nUNKNOWN = \"a\\d\"\r\nEMPTY = \"\" \"a\"\r\ncheck(\"\\\"a\\\" + )\")\r\nNAME = b\"n\\x6d\"\r\nBYTES = b\"\\xff\"\r\nHOLE = f\"a {name}\"\r\nSUM = \"z\" + name\r\nLONE = \"\\ud800\"\r\n",
        texts: &[
            ("A \"doc\".", &["A ", "\\\"", "doc", "\\\"", "."]),
            ("a\"b\u{96ea}", &["a", "\\\"", "b", "\\u96ea"]),
            ("one\ntwo", &["one", "\r\n", "two"]),
            ("xy", &["x", "y"]),
            ("xy", &["x", "y"]),
            ("a\\d", &[]),
            ("a\\d", &[]),
            ("a", &["a"]),
            ("\"a\" + )", &["\\\"", "a", "\\\"", " + )"]),
            ("nm", &["n", "\\x6d"]),
            ("z", &[]),
        ],
        unfixed: &["b\"\\xff\"", "f\"a {name}\"", "\"z\" + name", "\"\\ud800\""],
    },
];

/// The `text` of every node of `tree` that is no comment, in order, with the
/// pointer of the node.
fn strings_of<'a>(tree: &'a Value, pointer: &str, found: &mut Vec<(String, &'a str)>) {
    if tree["kind"] != "Comment"
        && let Some(text) = tree["text"].as_str()
    {
        found.push((pointer.to_owned(), text));
    }
    for key in ["children", "arguments"] {
        for (at, child) in tree[key].as_array().into_iter().flatten().enumerate() {
            strings_of(child, &format!("{pointer}/{key}/{at}"), found);
        }
    }
}

/// The tree the plugin of `lang` gives of the file of `case`.
fn tree_of(lang: &Lang, case: &Strings) -> wire::Source<Value> {
    let file = format!("strings{}", lang.exts[0]);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::write(root.join(case.file.0), case.file.1).unwrap();
    fs::write(root.join(&file), case.source).unwrap();

    let mut plugin = Plugin::start(&(lang.plugin)(), &root);
    plugin.initialize(&root);
    let mut unit = unit_of(std::slice::from_ref(&file), "strings");
    unit.files[0].source_ast = true;
    let params = IndexParams {
        project: wire::ProjectRef {
            root: root.to_string_lossy().into_owned(),
        },
        units: vec![unit],
        files: vec![file],
        tests: Vec::new(),
        context: wire::Context::default(),
    };
    let result = together(plugin.call::<Value>(wire::INDEX, params));
    assert_eq!(plugin.finish(), Some(0));
    eprintln!("{} {}", result["incomplete"], result["notices"]);
    serde_json::from_value(result["sources"][0].clone()).unwrap()
}

#[test]
fn the_strings_of_a_syntax_tree_are_their_values_at_their_places() {
    for lang in LANGS {
        if !lang.capabilities.contains(&"source-ast") {
            continue;
        }
        let case = STRINGS
            .iter()
            .find(|case| case.language == lang.id)
            .unwrap_or_else(|| panic!("{} gives trees and has no strings to check", lang.id));
        let source = tree_of(lang, case);
        source.validate(case.source).unwrap();
        let written = |[from, to]: [u32; 2]| &case.source[from as usize..to as usize];

        let mut found = Vec::new();
        strings_of(&source.ast, "", &mut found);
        let found: Vec<_> = found
            .iter()
            .map(|(pointer, text)| {
                let entry = &source.mapping[&format!("{pointer}/text")];
                let segments: Vec<_> = entry
                    .text_map
                    .iter()
                    .flatten()
                    .map(|segment| written(segment.source_range))
                    .collect();
                (*text, segments)
            })
            .collect();
        let expected: Vec<_> = case
            .texts
            .iter()
            .map(|(text, segments)| (*text, segments.to_vec()))
            .collect();
        assert_eq!(found, expected, "{}", lang.id);

        for unfixed in case.unfixed {
            let (pointer, entry) = source
                .mapping
                .iter()
                .find(|(_, entry)| entry.range.is_some_and(|range| written(range) == *unfixed))
                .unwrap_or_else(|| panic!("{} places no {}", lang.id, unfixed));
            assert_eq!(entry.text_pointer, None, "{}", lang.id);
            assert_eq!(source.value_at(pointer).unwrap()["text"], Value::Null);
        }
    }
}
