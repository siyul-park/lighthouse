//! The Rust fences of host files, each a unit of its own, as rustdoc reads a
//! doctest: its own crate that uses the crate around the Markdown file from
//! outside, so a `use <crate>::` path is an reference to the crate's public symbols.
//! `context.crate` names a module file instead, and the fence is code
//! inside that module, where `crate::` and `super::` resolve.
//!
//! What the fences declare and call is reported in the coordinates of the
//! region's text. As rustdoc reads it, a `# ` line is code the page hides, and
//! `##` stands for a shown `#`; a fence with statements and no item around them
//! is the body of a `fn main`. A fence that is not valid Rust, or that uses
//! names the project does not hold, is a notice: prose shows fragments, and a
//! fragment is not a gap.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use lighthouse_protocol::{
    FileInfo, FileRef, Fragment, Incomplete, IndexParams, Node, ReferenceKind, Region, SymbolKind,
};

use crate::{
    index,
    names::Index,
    project::cargo::{Manifests, Package, TargetKind},
    project::{Root, SNIPPETS_DIR, Tree},
    provider::{Found, Governor, Options, governor, normalize, overlays, roots},
};

/// The context key that puts a fence inside the module a file declares.
const CRATE: &str = "crate";

/// The context key that hands on the info string of a fence.
const INFO: &str = "info";

struct Snippet<'a> {
    region: &'a Region,
    /// The text the compiler reads: the region's, with what is hidden unhidden.
    text: String,
    /// The lines the page hides.
    hidden: BTreeSet<u32>,
    /// Whether the text is statements, which are the body of a `fn main`.
    wrapped: bool,
    /// The path the region goes by, which no disk has.
    path: &'a str,
    /// The file the unit is, inside `path`.
    file: PathBuf,
    /// The module file the fence is code of, from `context.crate`.
    into: Option<PathBuf>,
    /// The package that governs the unit, as an index of the packages read.
    package: Option<usize>,
}

pub(crate) fn index(params: &IndexParams, files: &[FileRef], options: &Options) -> Found {
    let root = normalize(Path::new(&params.project.root));
    let mut result = Found::default();
    let mut snippets = snippets(&root, files);
    let mut tree = Tree::new(&root);
    tree.overlays = overlays(params, &root);
    let packages = packages(&root, &mut snippets, options, &mut tree, &mut result);
    for snippet in &snippets {
        tree.overlays
            .insert(snippet.file.clone(), snippet.text.clone());
    }
    for snippet in &snippets {
        add(&mut tree, snippet, packages.len() - 1, &mut result);
    }
    let index = Index::build(&tree, &packages);
    let mut crates = Manifests::default();
    let mut unresolved = Vec::new();
    for snippet in &snippets {
        let mut fragment = Fragment::default();
        if let Some(file) = tree.file_of(&snippet.file) {
            let source = &tree.files[file];
            // A `mod name;` the fence shows has no file to find; only a fence
            // that does not parse is not analysed.
            match tree.problems.iter().find(|(rel, reason)| {
                *rel == source.rel && reason.starts_with(|c: char| c.is_ascii_digit())
            }) {
                Some((_, reason)) => result.notices.push(format!(
                    "{}: the Rust fence is not valid Rust and is not analysed: {}",
                    snippet.region.label,
                    reason
                        .split_once(": ")
                        .map_or(reason.as_str(), |(_, why)| why)
                )),
                None => {
                    fragment = index::fragment(&index, file).0;
                    if imports_unknown(&fragment, &tree) {
                        unresolved.push(snippet.region.label.as_str());
                    }
                    fragment = shown(fragment, snippet);
                }
            }
        }
        // The edition the fence asks for, or the one of the crate around it.
        let edition = edition_of(snippet.region)
            .or_else(|| crates.edition(&root, &root.join(snippet.path)).ok());
        fragment.file = FileInfo {
            path: snippet.path.to_owned(),
            ..FileInfo::default()
        };
        if let Some(edition) = edition {
            fragment
                .file
                .attributes
                .insert("edition".to_owned(), edition.into());
        }
        result.fragments.push(fragment);
    }
    if let Some(first) = unresolved.first() {
        result.notices.push(format!(
            "{} Rust fence(s) use names the project does not hold (another crate, or what the prose defines); their references stay syntactic, e.g. in {first}",
            unresolved.len()
        ));
    }
    result
        .fragments
        .sort_by(|a, b| a.file.path.cmp(&b.file.path));
    result
}

/// `fragment` without what the plugin added and what the page hides: the
/// wrapper of statements and every symbol that starts on a hidden line. What
/// they declared or called is the module's, and a comment on a hidden line goes.
/// A reference on a hidden line stays: it is written there.
fn shown(mut fragment: Fragment, snippet: &Snippet) -> Fragment {
    let hidden = |line: u32| snippet.hidden.contains(&line);
    let wrapper = |name: &str, owner: &Option<String>, kind| {
        snippet.wrapped && name == "main" && owner.is_none() && kind == SymbolKind::Function
    };
    let dropped: BTreeSet<String> = fragment
        .symbols
        .iter()
        .filter(|s| wrapper(&s.name, &s.owner, s.kind) || hidden(s.span.start.line))
        .map(|s| s.id.clone())
        .collect();
    let module = fragment.modules.first().map(|m| m.path.clone());
    fragment.symbols.retain_mut(|symbol| {
        symbol.file = snippet.path.to_owned();
        if symbol.owner.as_ref().is_some_and(|o| dropped.contains(o)) {
            symbol.owner = None;
        }
        !dropped.contains(&symbol.id)
    });
    fragment.functions.retain_mut(|function| {
        function.events.retain(|e| !hidden(e.span.start.line));
        !dropped.contains(&function.symbol)
    });
    fragment.references.retain_mut(|holder| {
        if matches!(&holder.from, Node::Symbol(id) if dropped.contains(id)) {
            holder.from = Node::Module(module.clone().unwrap_or_default());
        }
        holder
            .references
            .retain(|reference| !dropped.contains(&reference.to));
        !holder.references.is_empty()
    });
    fragment.comments.retain_mut(|comment| {
        if comment
            .attached_to
            .as_ref()
            .is_some_and(|id| dropped.contains(id))
        {
            comment.attached_to = None;
        }
        !hidden(comment.span.start.line)
    });
    fragment
}

/// The units of the regions, in the order of the request.
fn snippets<'a>(root: &Path, files: &'a [FileRef]) -> Vec<Snippet<'a>> {
    files
        .iter()
        .filter_map(|file| {
            let region = file.region.as_ref()?;
            let (text, hidden) = unhidden(&region.text);
            Some(Snippet {
                region,
                wrapped: syn::parse_file(&text).is_err(),
                text,
                hidden,
                path: &file.path,
                file: root.join(&file.path).join("snippet.rs"),
                into: region
                    .context
                    .get(CRATE)
                    .and_then(serde_json::Value::as_str)
                    .map(|path| normalize(&root.join(path))),
                package: None,
            })
        })
        .collect()
}

/// The text of a region as the compiler reads it, and the lines the page hides.
/// The `#` that hides a line, and the first of a shown `##`, becomes a space,
/// so that every line and column stays where it is.
fn unhidden(text: &str) -> (String, BTreeSet<u32>) {
    let mut hidden = BTreeSet::new();
    let mut read = String::with_capacity(text.len());
    for (line, number) in text.split_inclusive('\n').zip(1u32..) {
        let rest = line.trim_end_matches(['\r', '\n']).trim_start();
        let hides = rest == "#" || rest.starts_with("# ");
        if hides {
            hidden.insert(number);
        }
        if hides || rest.starts_with("##") {
            read.push_str(&line.replacen('#', " ", 1));
        } else {
            read.push_str(line);
        }
    }
    (read, hidden)
}

/// The edition a fence asks for: `edition2021` among the words of the info
/// string its injection hands on, split as rustdoc splits it.
fn edition_of(region: &Region) -> Option<String> {
    let info = region.context.get(INFO)?.as_str()?;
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
            None => snippet.path.to_owned(),
        };
        let home = match governor(root, &governed, &mut by_dir) {
            Governor::Manifest(dir) => Some(dir),
            Governor::Failed(reason) => {
                result.incomplete.push(Incomplete {
                    path: Some(snippet.path.to_owned()),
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
            label: snippet.path.to_owned(),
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
            path: Some(snippet.path.to_owned()),
            reason: format!(
                "`context.{CRATE}` names {}, which is no module file of a package of the project",
                file.display()
            ),
        });
        return;
    };
    let name: String = snippet
        .path
        .replace(&format!("{SNIPPETS_DIR}/"), "")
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
