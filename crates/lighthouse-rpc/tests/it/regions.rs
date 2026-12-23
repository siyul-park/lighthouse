//! What the host makes of the regions of host files, per language: the case
//! `tests/conformance/regions/<language>` is a project, the pages of it that
//! host regions, and the model the language's provider gives them through the
//! adapter. Regenerate with `UPDATE_GOLDEN=1 cargo test -p lighthouse-rpc
//! --test it regions` and read the diff.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use crate::support::{
    self,
    model::{case, claimed, connect, golden, index},
};
use lighthouse_model::ucm::File;
use lighthouse_plugin::{LanguageProvider, Region, Source, Workspace};
use lighthouse_protocol::{self as wire, hash};
use serde::Deserialize;
use serde_json::{Value, json};

/// A page of a case that hosts regions.
#[derive(Deserialize)]
struct Page {
    path: String,
    #[serde(default)]
    test: bool,
    /// What the injection hands the provider besides `example` and `info`.
    #[serde(default)]
    context: BTreeMap<String, Value>,
}

/// The regions of a page, as an injection that selects its fences would.
struct Hosted {
    file: File,
    text: String,
    regions: Vec<Region>,
}

/// The pages with the fences whose language the provider answers to, selected
/// from the syntax tree the Markdown provider gives, with its maps.
fn hosted(root: &Path, pages: &[Page], provider: &dyn LanguageProvider) -> Vec<Hosted> {
    let manifest = provider.manifest();
    let markdown = connect(&lighthouse_test_support::lang_markdown(), root);
    let mut workspace = Workspace::new(root);
    workspace.source_globs = vec!["**/*.md".to_owned()];
    pages
        .iter()
        .map(|page| {
            let text = fs::read_to_string(root.join(&page.path)).unwrap();
            let file = File {
                path: page.path.clone().into(),
                lang: "markdown".to_owned(),
                test: page.test,
                ..File::default()
            };
            let source = Source {
                file: &file,
                text: &text,
                regions: &[],
            };
            let indexed = index(&*markdown, &workspace, &page.path, &[source], &[]);
            let tree = &indexed.units[0].sources[0];
            let mut pointers = Vec::new();
            fences(&tree.ast, String::new(), &mut pointers);
            let regions = pointers
                .into_iter()
                .filter(|(_, lang, _)| *lang == manifest.id || manifest.aliases.contains(lang))
                .map(|(pointer, _, info)| {
                    let scalar = tree.mapping[&pointer].text_pointer.clone().unwrap();
                    let at = &tree.mapping[&scalar];
                    let mut context: serde_json::Map<String, Value> =
                        page.context.clone().into_iter().collect();
                    context.insert("example".to_owned(), true.into());
                    context.insert("info".to_owned(), info.into());
                    Region {
                        id: format!("{}:{pointer}", page.path),
                        node_pointer: pointer.clone(),
                        provider: manifest.id.clone(),
                        syntax: None,
                        context: context.into(),
                        text: tree.value_at(&scalar).unwrap().as_str().unwrap().to_owned(),
                        source_range: at.range.unwrap(),
                        text_map: at.text_map.clone(),
                    }
                })
                .collect();
            Hosted {
                file,
                text,
                regions,
            }
        })
        .collect()
}

/// The code blocks of a Markdown tree in document order: pointer, language and
/// info string.
fn fences(node: &Value, pointer: String, out: &mut Vec<(String, String, String)>) {
    if node["kind"] == "code_block" {
        let word = |key: &str| node[key].as_str().unwrap_or_default().to_owned();
        out.push((pointer.clone(), word("lang"), word("info")));
    }
    match node {
        Value::Object(object) => {
            for (key, child) in object {
                fences(child, format!("{pointer}/{key}"), out);
            }
        }
        Value::Array(array) => {
            for (at, child) in array.iter().enumerate() {
                fences(child, format!("{pointer}/{at}"), out);
            }
        }
        _ => {}
    }
}

/// Asks the plugin itself for the regions, as the adapter does: what a reply
/// says outside the protocol schema is lost in the adapter, and fails here.
fn hold_to_schema(plugin: &Path, root: &Path, language: &str, hosted: &[Hosted], files: &[String]) {
    let regions = hosted
        .iter()
        .flat_map(|host| {
            host.regions.iter().enumerate().map(move |(at, region)| {
                let page = &host.file.path;
                let name = page.file_name().unwrap().to_string_lossy();
                let path = page.with_file_name(".lighthouse-snippets");
                wire::FileRef {
                    path: path
                        .join(format!("{name}.{}", at + 1))
                        .to_string_lossy()
                        .into_owned(),
                    hash: hash::sha256(&region.text),
                    source_ast: false,
                    region: Some(wire::Region {
                        label: format!("{}:1", page.display()),
                        text: region.text.clone(),
                        context: region.context.clone(),
                    }),
                }
            })
        })
        .collect();
    let mut process = support::Plugin::start(plugin, root);
    process.initialize(root);
    process.call::<Value>(
        wire::INDEX,
        wire::IndexParams {
            project: wire::ProjectRef {
                root: root.to_string_lossy().into_owned(),
            },
            language: language.to_owned(),
            units: vec![wire::UnitRef {
                id: "#regions".to_owned(),
                key: String::new(),
                files: regions,
                imports: BTreeMap::new(),
            }],
            files: files.to_vec(),
            tests: Vec::new(),
            context: wire::Context::default(),
        },
    );
    assert_eq!(process.finish(), Some(0));
}

/// The model of the regions of a case, as the provider of `plugin` gives it.
fn modelled(case: &Path, plugin: &Path) -> Value {
    let root = case.join("project").canonicalize().unwrap();
    let pages: Vec<Page> =
        serde_json::from_str(&fs::read_to_string(case.join("pages.json")).unwrap()).unwrap();
    let provider = connect(plugin, &root);
    let hosted = hosted(&root, &pages, &*provider);
    let sources: Vec<Source<'_>> = hosted
        .iter()
        .filter(|host| !host.regions.is_empty())
        .map(|host| Source {
            file: &host.file,
            text: &host.text,
            regions: &host.regions,
        })
        .collect();
    let mut files = claimed(&root, &*provider);
    // A page is no file of the project's code, also for the provider of its
    // own language.
    files.retain(|file| !pages.iter().any(|page| page.path == *file));
    hold_to_schema(plugin, &root, &provider.manifest().id, &hosted, &files);
    let workspace = Workspace::new(&root);
    let mut indexed = index(&*provider, &workspace, "#regions", &sources, &files);
    let unit = indexed.units.remove(0);
    indexed.notices.extend(unit.notices);
    indexed.incomplete.extend(unit.incomplete);
    json!({
        "fragments": unit.fragments,
        "notices": indexed.notices,
        "incomplete": indexed.incomplete,
    })
}

fn regions(language: &str) -> PathBuf {
    case("regions", language)
}

#[test]
fn go_regions_keep_their_model() {
    if let Some(plugin) = lighthouse_test_support::lang_go() {
        golden(&regions("go"), &modelled(&regions("go"), &plugin));
    }
}

#[test]
fn rust_regions_keep_their_model() {
    let plugin = lighthouse_test_support::lang_rust();
    golden(&regions("rust"), &modelled(&regions("rust"), &plugin));
}

#[test]
fn typescript_regions_keep_their_model() {
    if let Some(plugin) = lighthouse_test_support::lang_typescript() {
        golden(
            &regions("typescript"),
            &modelled(&regions("typescript"), &plugin),
        );
    }
}

#[test]
fn python_regions_keep_their_model() {
    if let Some(plugin) = lighthouse_test_support::lang_python() {
        golden(&regions("python"), &modelled(&regions("python"), &plugin));
    }
}

#[test]
fn regions_of_data_and_prose_keep_their_model() {
    let found: serde_json::Map<String, Value> = [
        ("yaml", lighthouse_test_support::lang_yaml()),
        ("toml", lighthouse_test_support::lang_toml()),
        ("markdown", lighthouse_test_support::lang_markdown()),
    ]
    .into_iter()
    .map(|(language, plugin)| (language.to_owned(), modelled(&regions("host"), &plugin)))
    .collect();
    golden(&regions("host"), &found.into());
}
