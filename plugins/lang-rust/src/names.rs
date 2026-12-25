//! Names: what every module declares and imports, and syntactic resolution of
//! paths through the `mod` tree, `use` declarations (globs, renames, `self`,
//! `super`, `crate`) and the extern prelude of workspace crates.

mod declare;
mod query;
mod resolve;

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    rc::Rc,
};

use lighthouse_protocol::{Span, SymbolKind, Visibility};
use quote::ToTokens;
use syn::{Item, UseTree};

use crate::{
    extent::span_of,
    project::{Tree, vis},
    syntax::doc_of,
};

/// Attributes that make a function a test, matched on the whole path:
/// `test`, `tokio::test`, `rstest`, `test_case::test_case`, ...
pub(crate) const TEST_ATTRIBUTES: [&str; 12] = [
    "test",
    "tokio::test",
    "async_std::test",
    "actix_rt::test",
    "actix_web::test",
    "sqlx::test",
    "wasm_bindgen_test::wasm_bindgen_test",
    "wasm_bindgen_test",
    "rstest",
    "rstest::rstest",
    "test_case",
    "test_case::test_case",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Ns {
    Type,
    Value,
}

/// What a path denotes.
#[derive(Debug, Clone)]
pub(crate) enum Res {
    Module(ModId),
    Item(Sym),
    /// `Type::name` where `name` is not a variant: an associated item.
    Assoc(Sym, String),
    /// A crate or item outside the project.
    External,
}

/// A path as written with its first segment expanded, and whether it starts
/// outside the project.
#[derive(Default)]
pub(crate) struct Written {
    pub(crate) path: Vec<String>,
    pub(crate) leaves: bool,
}

pub(crate) struct Index<'t> {
    pub(crate) tree: &'t Tree,
    pub(crate) names: Vec<ModNames>,
    pub(crate) externs: Vec<BTreeMap<String, ModId>>,
    pub(crate) fields: HashMap<String, BTreeMap<String, Field>>,
    pub(crate) variants: HashMap<String, BTreeMap<String, Sym>>,
    pub(crate) aliases: HashMap<String, (syn::Type, TyCx)>,
    pub(crate) assoc: HashMap<String, BTreeMap<String, Vec<Assoc>>>,
    pub(crate) trait_impls: HashMap<String, Vec<Sym>>,
    /// The project traits each type states that it implements, by id, as the
    /// type's own fragment says them: an impl block counts when it declares a
    /// member or sits in the file of the type's module.
    pub(crate) implementing: HashMap<String, Vec<String>>,
    pub(crate) trait_methods: HashMap<String, BTreeMap<String, Assoc>>,
    pub(crate) sigs: HashMap<String, Sig>,
    pub(crate) variant_owner: HashMap<String, Sym>,
    pub(crate) trait_docs: HashMap<String, String>,
    /// Inherent methods by name, with whether each is `pub`: the candidates of
    /// a call whose receiver type is unknown.
    pub(crate) inherent_methods: HashMap<String, Vec<(String, ModId, bool)>>,
    pub(crate) exported: HashSet<String>,
    pub(crate) exported_mods: HashSet<ModId>,
    children: HashMap<(ModId, String), ModId>,
}

impl<'t> Index<'t> {
    /// Declares every module's items, then its impl blocks, then settles
    /// which items are exported.
    pub(crate) fn build(tree: &'t Tree, packages: &[crate::project::cargo::Package]) -> Self {
        let mut children: HashMap<(ModId, String), ModId> = tree.aliases.clone();
        for (at, m) in tree.mods.iter().enumerate() {
            if let Some(parent) = m.parent {
                children.entry((parent, m.name.clone())).or_insert(at);
            }
        }
        let mut index = Self {
            tree,
            names: (0..tree.mods.len()).map(|_| ModNames::default()).collect(),
            externs: externs(tree, packages),
            fields: HashMap::new(),
            variants: HashMap::new(),
            aliases: HashMap::new(),
            assoc: HashMap::new(),
            trait_impls: HashMap::new(),
            implementing: HashMap::new(),
            trait_methods: HashMap::new(),
            sigs: HashMap::new(),
            variant_owner: HashMap::new(),
            trait_docs: HashMap::new(),
            inherent_methods: HashMap::new(),
            exported: HashSet::new(),
            exported_mods: HashSet::new(),
            children,
        };
        for m in 0..tree.mods.len() {
            index.declare(m);
        }
        for m in 0..tree.mods.len() {
            index.impls(m);
        }
        index.settle_exports();
        index
    }
}

pub(crate) type ModId = usize;

/// A declared, nameable item of the project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sym {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) kind: SymbolKind,
    pub(crate) module: ModId,
    pub(crate) vis: Visibility,
}

/// Where a type written in source is read: its module, the type `Self` stands
/// for and the generic parameters in scope.
#[derive(Clone)]
pub(crate) struct TyCx {
    pub(crate) module: ModId,
    pub(crate) self_ty: Option<Sym>,
    pub(crate) generics: Generics,
}

/// Generic parameters in scope with the first trait bound of each.
pub(crate) type Generics = Rc<BTreeMap<String, Option<syn::Path>>>;

pub(crate) struct Field {
    pub(crate) ty: syn::Type,
    pub(crate) cx: TyCx,
    pub(crate) id: String,
}

pub(crate) struct Assoc {
    pub(crate) id: String,
    pub(crate) kind: SymbolKind,
    pub(crate) via_trait: Option<ViaTrait>,
}

#[derive(Clone)]
pub(crate) enum ViaTrait {
    Project(Sym),
    Foreign,
}

pub(crate) struct Sig {
    pub(crate) ret: Option<syn::Type>,
    pub(crate) cx: TyCx,
    /// The name of each parameter in order, `self` for the receiver; `None`
    /// for one written as a pattern that names no single binding.
    pub(crate) params: Vec<Option<String>>,
    /// The first parameter is the receiver, which a method call does not pass.
    pub(crate) receiver: bool,
}

#[derive(Default)]
pub(crate) struct ModNames {
    pub(crate) types: BTreeMap<String, Def>,
    pub(crate) values: BTreeMap<String, Def>,
    pub(crate) uses: Vec<UseEntry>,
}

#[derive(Debug, Clone)]
pub(crate) enum Def {
    Module(ModId, Visibility),
    Sym(Sym),
}

#[derive(Debug, Clone)]
pub(crate) struct UseEntry {
    pub(crate) vis: Visibility,
    pub(crate) path: Vec<String>,
    /// The bound name, `*` for a glob and `_` for an anonymous import.
    pub(crate) name: String,
    pub(crate) module: ModId,
    /// The `use` item the entry comes from, as written.
    pub(crate) span: Span,
}

pub(crate) fn symbol_id(module: &str, parts: &[&str], kind: SymbolKind) -> String {
    let mut id = module.to_owned();
    for part in parts {
        id.push_str("::");
        id.push_str(part);
    }
    id.push('#');
    id.push_str(kind_name(kind));
    id
}

pub(crate) fn kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Function => "function",
        SymbolKind::Method => "method",
        SymbolKind::Type => "type",
        SymbolKind::Field => "field",
        SymbolKind::Variant => "variant",
        SymbolKind::Const => "const",
        SymbolKind::Var => "var",
        SymbolKind::Interface => "interface",
        SymbolKind::Test => "test",
    }
}

pub(crate) fn is_test_fn(attrs: &[syn::Attribute]) -> bool {
    attrs
        .iter()
        .any(|a| TEST_ATTRIBUTES.contains(&crate::syntax::attr_path(a).as_str()))
}

pub(crate) fn generics_of(generics: &syn::Generics, outer: Option<&Generics>) -> Generics {
    let mut found: BTreeMap<String, Option<syn::Path>> =
        outer.map(|o| (**o).clone()).unwrap_or_default();
    for param in &generics.params {
        if let syn::GenericParam::Type(t) = param {
            found.insert(t.ident.to_string(), first_trait(t.bounds.iter()));
        }
    }
    if let Some(clause) = &generics.where_clause {
        for predicate in &clause.predicates {
            let syn::WherePredicate::Type(p) = predicate else {
                continue;
            };
            let syn::Type::Path(path) = &p.bounded_ty else {
                continue;
            };
            let Some(ident) = path.path.get_ident() else {
                continue;
            };
            if let Some(bound) = first_trait(p.bounds.iter()) {
                found.insert(ident.to_string(), Some(bound));
            }
        }
    }
    Rc::new(found)
}

pub(crate) fn first_trait<'a>(
    mut bounds: impl Iterator<Item = &'a syn::TypeParamBound>,
) -> Option<syn::Path> {
    bounds.find_map(|b| match b {
        syn::TypeParamBound::Trait(t) => Some(t.path.clone()),
        _ => None,
    })
}

/// `use` trees as `(path, bound name)` pairs.
pub(crate) fn flatten(
    tree: &UseTree,
    prefix: &mut Vec<String>,
    out: &mut Vec<(Vec<String>, String)>,
) {
    match tree {
        UseTree::Path(p) => {
            prefix.push(p.ident.to_string());
            flatten(&p.tree, prefix, out);
            prefix.pop();
        }
        UseTree::Name(n) => leaf(&n.ident.to_string(), None, prefix, out),
        UseTree::Rename(r) => leaf(
            &r.ident.to_string(),
            Some(r.rename.to_string()),
            prefix,
            out,
        ),
        UseTree::Glob(_) => out.push((prefix.clone(), "*".to_owned())),
        UseTree::Group(g) => {
            for item in &g.items {
                flatten(item, prefix, out);
            }
        }
    }
}

/// A type as source text without whitespace, for ids.
pub(crate) fn type_text(ty: &syn::Type) -> String {
    squash(&ty.to_token_stream().to_string())
}

/// The last segment of a path with its generic arguments, without whitespace.
pub(crate) fn path_text(path: &syn::Path) -> String {
    path.segments
        .last()
        .map_or_else(String::new, |s| squash(&s.to_token_stream().to_string()))
}

fn first_type_argument(segment: &syn::PathSegment) -> Option<&syn::Type> {
    let syn::PathArguments::AngleBracketed(args) = &segment.arguments else {
        return None;
    };
    args.args.iter().find_map(|a| match a {
        syn::GenericArgument::Type(t) => Some(t),
        _ => None,
    })
}

fn signature(sig: &syn::Signature, cx: TyCx) -> Sig {
    let ret = match &sig.output {
        syn::ReturnType::Type(_, ty) => Some((**ty).clone()),
        syn::ReturnType::Default => None,
    };
    let params = sig
        .inputs
        .iter()
        .map(|input| match input {
            syn::FnArg::Receiver(_) => Some("self".to_owned()),
            syn::FnArg::Typed(typed) => match &*typed.pat {
                syn::Pat::Ident(p) => Some(p.ident.to_string().trim_start_matches("r#").to_owned()),
                _ => None,
            },
        })
        .collect();
    Sig {
        ret,
        cx,
        params,
        receiver: sig.receiver().is_some(),
    }
}

fn externs(
    tree: &Tree,
    packages: &[crate::project::cargo::Package],
) -> Vec<BTreeMap<String, ModId>> {
    let libs: BTreeMap<&str, ModId> = tree
        .crates
        .iter()
        .filter(|c| c.kind == crate::project::cargo::TargetKind::Lib)
        .map(|c| (packages[c.package].name.as_str(), c.root))
        .collect();
    tree.crates
        .iter()
        .map(|c| {
            let package = &packages[c.package];
            let mut found = BTreeMap::new();
            for (extern_name, real) in &package.deps {
                if let Some(&root) = libs.get(real.as_str()) {
                    found.insert(extern_name.clone(), root);
                }
            }
            if c.kind != crate::project::cargo::TargetKind::Lib
                && let Some(&root) = libs.get(package.name.as_str())
            {
                found.insert(package.lib_name.clone(), root);
            }
            found
        })
        .collect()
}

fn leaf(
    ident: &str,
    rename: Option<String>,
    prefix: &[String],
    out: &mut Vec<(Vec<String>, String)>,
) {
    let mut path = prefix.to_vec();
    if ident != "self" {
        path.push(ident.to_owned());
    }
    let name = rename.or_else(|| path.last().cloned());
    if let Some(name) = name {
        out.push((path, name));
    }
}

fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}
