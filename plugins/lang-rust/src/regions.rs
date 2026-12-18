//! The Rust fences of host files, each a unit of its own, as rustdoc reads a
//! doctest: its own crate that uses the crate around the Markdown file from
//! outside, so a `use <crate>::` path is an reference to the crate's public symbols.
//! `context.crate` names a module file instead, and the fence is code
//! inside that module, where `crate::` and `super::` resolve.
//!
//! What the fences declare and call is reported in the host's coordinates. A
//! fence that is not valid Rust, or that uses names the project does not hold,
//! is a notice: prose shows fragments, and a fragment is not a gap.

mod remap;
mod text;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use lighthouse_protocol::{
    EmbeddedFile, EmbeddedRegion, FileInfo, Fragment, Incomplete, IndexParams, ReferenceKind,
};

use crate::{
    index,
    names::Index,
    project::cargo::{Manifests, Package, TargetKind},
    project::{Root, Tree},
    provider::{Found, Governor, Options, governor, normalize, overlays, roots},
};
use remap::{Lines, Remap};
use text::Text;

/// Where the units are, beside their Markdown file.
const DIR: &str = ".lighthouse-snippets";

/// The context key that puts a fence inside the module a file declares.
const CRATE: &str = "crate";

/// The context key that hands on the info string of a fence.
const INFO: &str = "info";

struct Snippet<'a> {
    host: &'a EmbeddedFile,
    source: &'a EmbeddedRegion,
    /// What the fence is: the text the compiler reads, wrapped when the fence
    /// is statements.
    text: Text,
    /// The file the unit is, which no disk has.
    file: PathBuf,
    /// The unit's module path, or the name of the module it is in `into`.
    label: String,
    /// The module file the fence is code of, from `context.crate`.
    into: Option<PathBuf>,
    /// The package that governs the unit, as an index of the packages read.
    package: Option<usize>,
    /// The edition the fence asks for, as an attribute of its info string.
    edition: Option<String>,
}

pub(crate) fn index(params: &IndexParams, files: &[&EmbeddedFile], options: &Options) -> Found {
    let root = normalize(Path::new(&params.project.root));
    let mut result = Found::default();
    let mut snippets = snippets(&root, files);
    let mut tree = Tree::new(&root);
    tree.overlays = overlays(params, &root);
    let packages = packages(&root, &mut snippets, options, &mut tree, &mut result);
    for snippet in &snippets {
        tree.overlays
            .insert(snippet.file.clone(), snippet.text.text.clone());
    }
    for snippet in &snippets {
        add(&mut tree, snippet, packages.len() - 1, &mut result);
    }
    let index = Index::build(&tree, &packages);
    // A host file with no fence worth reading has a fragment all the same.
    let mut by_host: BTreeMap<String, Fragment> = files
        .iter()
        .map(|host| {
            let fragment = Fragment {
                file: FileInfo {
                    path: host.path.clone(),
                    ..FileInfo::default()
                },
                ..Fragment::default()
            };
            (host.path.clone(), fragment)
        })
        .collect();
    let mut unresolved = Vec::new();
    let mut lost: BTreeMap<String, usize> = BTreeMap::new();
    for snippet in &snippets {
        let Some(file) = tree.file_of(&snippet.file) else {
            continue;
        };
        let source = &tree.files[file];
        // A `mod name;` the fence shows has no file to find; only a fence that
        // does not parse is not analysed.
        if let Some((_, reason)) = tree.problems.iter().find(|(rel, reason)| {
            *rel == source.rel && reason.starts_with(|c: char| c.is_ascii_digit())
        }) {
            result.notices.push(format!(
                "{}:{}: the Rust fence is not valid Rust and is not analysed: {}",
                snippet.host.path,
                Lines::of(&snippet.host.text)
                    .position(snippet.source.source_range[0] as usize)
                    .line,
                reason
                    .split_once(": ")
                    .map_or(reason.as_str(), |(_, why)| why)
            ));
            continue;
        }
        let (fragment, _) = index::fragment(&index, file);
        if imports_unknown(&fragment, &tree) {
            unresolved.push(snippet.host.path.as_str());
        }
        let lines = Lines::of(&snippet.host.text);
        let remap = Remap {
            text: &snippet.text,
            source,
            lines: &lines,
        };
        let (fragment, left_out) = remap.fragment(fragment, &snippet.host.path);
        *lost.entry(snippet.host.path.clone()).or_insert(0) += left_out;
        let entry = by_host.entry(snippet.host.path.clone()).or_default();
        entry.file = fragment.file;
        entry.modules.extend(fragment.modules);
        entry.symbols.extend(fragment.symbols);
        entry.references.extend(fragment.references);
        entry.functions.extend(fragment.functions);
        entry.tests.extend(fragment.tests);
        entry.comments.extend(fragment.comments);
    }
    for (path, count) in lost.into_iter().filter(|(_, count)| *count > 0) {
        result.notices.push(format!(
            "{path}: {count} reference(s) on text the page does not show were left out"
        ));
    }
    state_editions(&root, &snippets, &mut by_host, &mut result);
    if let Some(first) = unresolved.first() {
        result.notices.push(format!(
            "{} Rust fence(s) use names the project does not hold (another crate, or what the prose defines); their references stay syntactic, e.g. in {first}",
            unresolved.len()
        ));
    }
    result.fragments = by_host.into_values().collect();
    result
}

/// The attribute `edition` of each host file: the edition its fences ask for, or the
/// one of the crate around the file when none does. Fences that ask for
/// different editions leave the file without one: one attribute cannot say both.
fn state_editions(
    root: &Path,
    snippets: &[Snippet],
    by_host: &mut BTreeMap<String, Fragment>,
    result: &mut Found,
) {
    let mut crates = Manifests::default();
    for (path, fragment) in by_host.iter_mut() {
        let asked: BTreeSet<&str> = snippets
            .iter()
            .filter(|snippet| snippet.host.path == *path)
            .filter_map(|snippet| snippet.edition.as_deref())
            .collect();
        let edition = match asked.len() {
            0 => crates.edition(root, &root.join(path)).ok(),
            1 => asked.first().map(|edition| (*edition).to_owned()),
            _ => {
                result.notices.push(format!(
                    "{path}: the Rust fences ask for different editions; the file has none of its own"
                ));
                None
            }
        };
        if let Some(edition) = edition {
            fragment
                .file
                .attributes
                .insert("edition".to_owned(), edition.into());
        }
    }
}

/// The units of the fences, in the order of the files and of the fences.
fn snippets<'a>(root: &Path, files: &[&'a EmbeddedFile]) -> Vec<Snippet<'a>> {
    let mut found = Vec::new();
    for host in files {
        let mut sources: Vec<&EmbeddedRegion> = host.regions.iter().collect();
        sources.sort_by_key(|source| source.source_range);
        for (ordinal, source) in sources.into_iter().enumerate() {
            let shown = Text::of(source);
            let text = if syn::parse_file(&shown.text).is_ok() {
                shown
            } else {
                shown.wrapped()
            };
            let at = root.join(&host.path);
            let dir = at.parent().unwrap_or(root).join(DIR);
            let name = at
                .file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default();
            found.push(Snippet {
                host,
                source,
                text,
                file: dir
                    .join(format!("{name}.{}", ordinal + 1))
                    .join("snippet.rs"),
                label: format!("{}#{}", host.path, ordinal + 1),
                into: source
                    .context
                    .get(CRATE)
                    .and_then(serde_json::Value::as_str)
                    .map(|path| normalize(&root.join(path))),
                package: None,
                edition: edition_of(source),
            });
        }
    }
    found
}

/// The edition a fence asks for: `edition2021` among the words of the info
/// string its injection hands on, split as rustdoc splits it.
fn edition_of(source: &EmbeddedRegion) -> Option<String> {
    let info = source.context.get(INFO)?.as_str()?;
    info.split(|c: char| c.is_whitespace() || c == ',')
        .find_map(|word| {
            word.strip_prefix("edition")
                .filter(|year| year.len() == 4 && year.chars().all(|c| c.is_ascii_digit()))
        })
        .map(str::to_owned)
}

/// The packages that govern the units, read once each, and a last one for the
/// units no manifest governs. A unit's own package is read for its library,
/// a package a unit is code of for every target.
fn packages(
    root: &Path,
    snippets: &mut [Snippet],
    options: &Options,
    tree: &mut Tree,
    result: &mut Found,
) -> Vec<Package> {
    let mut by_dir = BTreeMap::new();
    let mut homes: Vec<Option<PathBuf>> = Vec::new();
    let mut whole = BTreeSet::new();
    for snippet in snippets.iter() {
        let governed = match &snippet.into {
            Some(file) => file
                .strip_prefix(root)
                .unwrap_or(file)
                .to_string_lossy()
                .into_owned(),
            None => snippet.host.path.clone(),
        };
        let home = match governor(root, &governed, &mut by_dir) {
            Governor::Manifest(dir) => Some(dir),
            Governor::Failed(reason) => {
                result.incomplete.push(Incomplete {
                    path: Some(snippet.host.path.clone()),
                    reason,
                });
                None
            }
            Governor::Nobody => None,
        };
        if let (Some(dir), Some(_)) = (&home, &snippet.into) {
            whole.insert(dir.clone());
        }
        homes.push(home);
    }
    let mut list = Vec::new();
    let mut at: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for dir in homes.iter().flatten() {
        if at.contains_key(dir) {
            continue;
        }
        if let Some(Ok(Some(package))) = by_dir.remove(dir) {
            at.insert(dir.clone(), list.len());
            list.push(package);
        }
    }
    for (snippet, home) in snippets.iter_mut().zip(&homes) {
        snippet.package = home.as_ref().and_then(|dir| at.get(dir).copied());
    }
    let whole: BTreeSet<usize> = whole
        .iter()
        .filter_map(|dir| at.get(dir).copied())
        .collect();
    for mut target in roots(&list, options.unpublished) {
        if target.kind == TargetKind::Lib || whole.contains(&target.package) {
            target.exported = true;
            tree.add_crate(target);
        }
    }
    list.push(Package {
        name: "snippets".to_owned(),
        lib_name: "snippets".to_owned(),
        publishable: false,
        targets: Vec::new(),
        deps: BTreeMap::new(),
        runtime: BTreeSet::new(),
        reads: Vec::new(),
    });
    list
}

/// Adds the unit to the tree: a crate of its own, or a module of the one it is
/// code of.
fn add(tree: &mut Tree, snippet: &Snippet, none: usize, result: &mut Found) {
    let Some(file) = &snippet.into else {
        tree.add_crate(Root {
            label: snippet.label.clone(),
            package: snippet.package.unwrap_or(none),
            kind: TargetKind::Example,
            file: snippet.file.clone(),
            exported: false,
            test_of: None,
        });
        return;
    };
    let module = tree.file_of(file).and_then(|at| {
        tree.mods
            .iter()
            .position(|module| module.file == at && module.inline.is_empty())
    });
    let Some(parent) = module else {
        result.incomplete.push(Incomplete {
            path: Some(snippet.host.path.clone()),
            reason: format!(
                "`context.{CRATE}` names {}, which is no module file of a package of the project",
                file.display()
            ),
        });
        return;
    };
    let name: String = snippet
        .label
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect();
    tree.add_snippet(parent, &format!("__{name}"), &snippet.file);
}

/// Whether the fence imports what the project holds no module for, the
/// standard library excepted.
fn imports_unknown(fragment: &Fragment, tree: &Tree) -> bool {
    fragment
        .references
        .iter()
        .flat_map(|h| &h.references)
        .any(|reference| {
            reference.kind == ReferenceKind::Import
                && !matches!(
                    reference.to.split(['/', ':']).next(),
                    Some("std" | "core" | "alloc")
                )
                && !tree.mods.iter().any(|module| module.path == reference.to)
        })
}
