//! The fragment of one source file: its modules, symbols, references, function
//! summaries and test cases.

use std::collections::HashSet;

use lighthouse_protocol::{
    Argument, FileInfo, Fragment, FunctionSummary, Module, Node, Position, Reference,
    ReferenceKind, Resolution, Span, Symbol, SymbolKind, TestCase, Visibility,
};
use quote::ToTokens;
use syn::{Attribute, Block, Item};

use crate::{
    comments,
    extent::{extent_of, span_of},
    functions::signature::signature_of,
    functions::{self, Home},
    names::{
        Generics, Index, ModId, Ns, Res, Sym, TyCx, ViaTrait, generics_of, is_test_fn, symbol_id,
    },
    project::{SourceFile, vis},
    syntax::{built_type, constructs, count_tokens, doc_of, signature_counts},
    tests,
};

mod types;

struct Extractor<'a> {
    idx: &'a Index<'a>,
    src: &'a SourceFile,
    frag: Fragment,
    seen: HashSet<SeenReference>,
    stats: MacroStats,
}

impl Extractor<'_> {
    fn module(&mut self, m: ModId) {
        let idx = self.idx;
        let module = &idx.tree.mods[m];
        let krate = &idx.tree.crates[module.krate];
        // An inline `#[cfg(test)]` module tests the module around it.
        let enclosing = module.parent.filter(|_| module.cfg_test);
        let test_of = match enclosing {
            Some(parent) => Some(idx.module_path(parent).to_owned()),
            None => krate.test_of.clone(),
        };
        self.frag.modules.push(Module {
            path: module.path.clone(),
            name: Some(module.name.clone()),
            test_of,
        });
        self.imports(m);
        for item in idx.tree.items(m) {
            self.item(m, item);
        }
    }

    fn imports(&mut self, m: ModId) {
        let idx = self.idx;
        let from = idx.module_path(m).to_owned();
        for entry in &idx.names[m].uses {
            if let Some((to, external)) = self.import_target(m, &entry.path)
                && to != from
            {
                self.reference(
                    ReferenceKind::Import,
                    Node::Module(from.clone()),
                    (to, external),
                    Resolution::Syntactic,
                    entry.span,
                    Vec::new(),
                );
            }
        }
    }

    /// The module an import depends on, or the external crate it names, and
    /// whether it is external.
    fn import_target(&self, m: ModId, path: &[String]) -> Option<(String, bool)> {
        let first = path.first()?;
        let found = self
            .idx
            .resolve_path(m, path, Ns::Type, &[])
            .or_else(|| self.idx.resolve_path(m, path, Ns::Value, &[]));
        match found {
            Some(Res::Module(target)) => Some((self.idx.module_path(target).to_owned(), false)),
            Some(Res::Item(sym) | Res::Assoc(sym, _)) => {
                Some((self.idx.module_path(sym.module).to_owned(), false))
            }
            Some(Res::External) => Some((first.clone(), true)),
            None if !matches!(first.as_str(), "crate" | "self" | "super") => {
                Some((first.clone(), true))
            }
            None => None,
        }
    }

    /// Reports a reference once per relation and place; `to` is the target and
    /// whether it is declared outside the project.
    fn reference(
        &mut self,
        kind: ReferenceKind,
        from: Node,
        (to, external): (String, bool),
        resolution: Resolution,
        span: Span,
        arguments: Vec<Argument>,
    ) {
        let at = (span.start.line, span.start.col, span.end.line, span.end.col);
        if self
            .seen
            .insert((kind, node_key(&from), to.clone(), resolution, at))
        {
            self.frag.hold(
                from,
                Reference {
                    kind,
                    to,
                    resolution,
                    span,
                    when: Default::default(),
                    external,
                    arguments,
                },
            );
        }
    }

    fn item(&mut self, m: ModId, item: &Item) {
        match item {
            Item::Fn(f) => self.free_fn(m, f),
            Item::Struct(s) => {
                self.type_item(m, &s.ident, &s.vis, &s.attrs, s, Shape::Struct(&s.fields))
            }
            Item::Union(u) => {
                let fields = syn::Fields::Named(u.fields.clone());
                self.type_item(m, &u.ident, &u.vis, &u.attrs, u, Shape::Struct(&fields));
            }
            Item::Enum(e) => self.type_item(m, &e.ident, &e.vis, &e.attrs, e, Shape::Enum(e)),
            Item::Type(t) => self.type_item(m, &t.ident, &t.vis, &t.attrs, t, Shape::Plain),
            Item::Const(c) => {
                self.value_item(m, &c.ident, &c.vis, &c.attrs, c, SymbolKind::Const);
                self.initializer(m, &c.ident, SymbolKind::Const, &c.expr);
            }
            Item::Static(s) => {
                self.value_item(m, &s.ident, &s.vis, &s.attrs, s, SymbolKind::Var);
                self.initializer(m, &s.ident, SymbolKind::Var, &s.expr);
            }
            Item::Trait(t) => self.trait_item(m, t),
            Item::Impl(i) => self.impl_item(m, i),
            Item::Macro(mac) => self.item_macro(mac),
            _ => {}
        }
    }

    fn free_fn(&mut self, m: ModId, f: &syn::ItemFn) {
        let name = f.sig.ident.to_string();
        let test = is_test_fn(&f.attrs);
        let kind = if test {
            SymbolKind::Test
        } else {
            SymbolKind::Function
        };
        let module = self.idx.module_path(m).to_owned();
        let id = symbol_id(&module, &[&name], kind);
        let visibility = self.idx.visibility(vis(&f.vis), m, &id);
        self.declare(Symbol {
            id: id.clone(),
            kind,
            visibility,
            owner: None,
            span: span_of(self.src, f),
            extent: Some(extent_of(self.src, f)),
            doc: doc_of(&f.attrs),
            name: name.clone(),
            ..self.blank()
        });
        let cx = TyCx {
            module: m,
            self_ty: None,
            generics: generics_of(&f.sig.generics, None),
        };
        // A free function that returns a type of its own module builds it.
        let role = Role {
            implementation: false,
            constructs: built_type(&f.sig)
                .and_then(|ty| self.idx.type_sym(ty, &cx))
                .is_some_and(|sym| sym.id.rsplit_once("::").is_some_and(|(m, _)| m == module)),
        };
        let home = Home {
            kind,
            module_path: module,
            parts: vec![name],
            cx,
        };
        self.summarize(
            &id,
            &home,
            &f.sig,
            &f.block,
            (test.then_some(f.attrs.as_slice()), role),
        );
    }

    /// Records a declared symbol.
    fn declare(&mut self, symbol: Symbol) {
        self.frag.symbols.push(symbol);
    }

    /// The symbol a declaration starts from: everything a declaration of this
    /// file shares, and placeholders for what each one says itself.
    fn blank(&self) -> Symbol {
        let at = Position { line: 1, col: 1 };
        Symbol {
            id: String::new(),
            kind: SymbolKind::Function,
            visibility: Visibility::Private,
            owner: None,
            file: self.src.rel.clone(),
            span: Span { start: at, end: at },
            extent: None,
            doc: None,
            name: String::new(),
            role: None,
            optional: false,
            type_ref: None,
            embedded: false,
            provides: Vec::new(),
            requires: Vec::new(),
            implementable: false,
            implements: Vec::new(),
        }
    }

    /// Records the summary, the references and, for tests, the test case of one
    /// function; functions declared in its body follow as symbols of their own.
    fn summarize(
        &mut self,
        id: &str,
        home: &Home,
        sig: &syn::Signature,
        block: &Block,
        (test, role): (Option<&[Attribute]>, Role),
    ) {
        let measures = functions::analyze(self.idx, self.src, home, sig, block);
        self.stats.unread += measures.unread_macros;
        for u in &measures.sites {
            self.reference(
                u.kind,
                Node::Symbol(id.to_owned()),
                (u.to.clone(), u.external),
                u.resolution,
                u.span,
                u.arguments.clone(),
            );
        }
        let top_level = block
            .stmts
            .iter()
            .filter(|s| !matches!(s, syn::Stmt::Item(_)))
            .count();
        let (params, returns) = signature_counts(sig);
        let signature = signature_of(self.idx, &home.cx, sig);
        self.frag.functions.push(FunctionSummary {
            symbol: id.to_owned(),
            max_nesting: measures.max_nesting,
            statements: measures.statements,
            top_level: u32::try_from(top_level).unwrap_or(u32::MAX),
            params,
            returns,
            tokens: count_tokens(block.to_token_stream()),
            flow: measures.flow,
            forwards_to: measures.forwards_to,
            signature,
            events: Vec::new(),
            manual_assertions: 0,
            implementation: role.implementation,
            constructs: role.constructs,
            configures: None,
            pending: None,
        });
        if let Some(attrs) = test {
            self.frag.tests.push(TestCase {
                symbol: id.to_owned(),
                nesting: 0,
                style: tests::style(attrs, block),
                targets: measures
                    .uses
                    .iter()
                    .filter(|u| u.resolution != Resolution::Heuristic)
                    .map(|u| u.to.clone())
                    .collect(),
            });
        }
        for nested in &measures.nested {
            self.nested_fn(id, home, nested);
        }
    }

    fn nested_fn(&mut self, outer: &str, home: &Home, f: &syn::ItemFn) {
        let name = f.sig.ident.to_string();
        let mut parts = home.parts.clone();
        parts.push(name.clone());
        let ids: Vec<&str> = parts.iter().map(String::as_str).collect();
        let id = symbol_id(&home.module_path, &ids, SymbolKind::Function);
        self.declare(Symbol {
            id: id.clone(),
            kind: SymbolKind::Function,
            visibility: Visibility::Private,
            owner: Some(outer.to_owned()),
            span: span_of(self.src, f),
            extent: Some(extent_of(self.src, f)),
            doc: doc_of(&f.attrs),
            name,
            ..self.blank()
        });
        let inner = Home {
            kind: SymbolKind::Function,
            module_path: home.module_path.clone(),
            parts,
            cx: TyCx {
                module: home.cx.module,
                self_ty: None,
                generics: generics_of(&f.sig.generics, None),
            },
        };
        self.summarize(&id, &inner, &f.sig, &f.block, (None, Role::default()));
    }

    /// Records what the initializer of a const or static uses, as references of the
    /// item: a function named in a table of handlers is used there.
    fn initializer(&mut self, m: ModId, ident: &syn::Ident, kind: SymbolKind, init: &syn::Expr) {
        let module = self.idx.module_path(m).to_owned();
        let name = ident.to_string();
        let id = symbol_id(&module, &[&name], kind);
        let sig: syn::Signature = syn::parse_quote!(fn initializer());
        let block: Block = syn::parse_quote!({ #init });
        let home = Home {
            kind,
            module_path: module,
            parts: vec![name],
            cx: TyCx {
                module: m,
                self_ty: None,
                generics: generics_of(&syn::Generics::default(), None),
            },
        };
        let measures = functions::analyze(self.idx, self.src, &home, &sig, &block);
        for u in &measures.sites {
            self.reference(
                u.kind,
                Node::Symbol(id.clone()),
                (u.to.clone(), u.external),
                u.resolution,
                u.span,
                u.arguments.clone(),
            );
        }
    }

    fn value_item(
        &mut self,
        m: ModId,
        ident: &syn::Ident,
        v: &syn::Visibility,
        attrs: &[Attribute],
        item: &impl ToTokens,
        kind: SymbolKind,
    ) {
        let name = ident.to_string();
        let module = self.idx.module_path(m).to_owned();
        let id = symbol_id(&module, &[&name], kind);
        let visibility = self.idx.visibility(vis(v), m, &id);
        self.declare(Symbol {
            id,
            kind,
            visibility,
            owner: None,
            span: span_of(self.src, item),
            extent: Some(extent_of(self.src, item)),
            doc: doc_of(attrs),
            name,
            ..self.blank()
        });
    }

    fn trait_item(&mut self, m: ModId, t: &syn::ItemTrait) {
        let name = t.ident.to_string();
        let module = self.idx.module_path(m).to_owned();
        let id = symbol_id(&module, &[&name], SymbolKind::Interface);
        let visibility = self.idx.visibility(vis(&t.vis), m, &id);
        self.declare(Symbol {
            id: id.clone(),
            kind: SymbolKind::Interface,
            visibility,
            owner: None,
            span: span_of(self.src, t),
            extent: Some(extent_of(self.src, t)),
            doc: doc_of(&t.attrs),
            name: name.clone(),
            ..self.blank()
        });
        let self_ty = self.idx.names[m].types.get(&name).and_then(|d| match d {
            crate::names::Def::Sym(s) => Some(s.clone()),
            crate::names::Def::Module(..) => None,
        });
        let outer = generics_of(&t.generics, None);
        for item in &t.items {
            let syn::TraitItem::Fn(f) = item else {
                continue;
            };
            let method = f.sig.ident.to_string();
            let method_id = symbol_id(&module, &[&name, &method], SymbolKind::Method);
            self.declare(Symbol {
                id: method_id.clone(),
                kind: SymbolKind::Method,
                visibility,
                owner: Some(id.clone()),
                span: span_of(self.src, f),
                extent: Some(extent_of(self.src, f)),
                doc: doc_of(&f.attrs),
                name: method.clone(),
                ..self.blank()
            });
            let Some(block) = &f.default else {
                continue;
            };
            let home = Home {
                kind: SymbolKind::Method,
                module_path: module.clone(),
                parts: vec![name.clone(), method],
                cx: TyCx {
                    module: m,
                    self_ty: self_ty.clone(),
                    generics: generics_of(&f.sig.generics, Some(&outer)),
                },
            };
            self.summarize(&method_id, &home, &f.sig, block, (None, Role::default()));
        }
    }

    fn impl_item(&mut self, m: ModId, i: &syn::ItemImpl) {
        let idx = self.idx;
        let generics = generics_of(&i.generics, None);
        let base_cx = TyCx {
            module: m,
            self_ty: None,
            generics: generics.clone(),
        };
        let owner = idx.impl_owner(&i.self_ty, &base_cx);
        let via = self.trait_of(m, i);
        let module = owner
            .as_ref()
            .map_or_else(|| idx.module_path(m), |o| idx.module_path(o.module))
            .to_owned();
        let parts = idx.impl_parts(i, owner.as_ref());
        let ctx = ImplCtx {
            m,
            module,
            parts,
            owner: owner.clone(),
            via: via.clone(),
            generics,
            owner_vis: owner
                .as_ref()
                .map(|o| idx.visibility(o.vis, o.module, &o.id)),
        };
        for item in &i.items {
            self.impl_member(&ctx, i, item);
        }
    }

    fn trait_of(&self, m: ModId, i: &syn::ItemImpl) -> Option<ViaTrait> {
        let (_, path, _) = i.trait_.as_ref()?;
        let segments: Vec<String> = path.segments.iter().map(|s| s.ident.to_string()).collect();
        Some(match self.idx.resolve_path(m, &segments, Ns::Type, &[]) {
            Some(Res::Item(t)) if t.kind == SymbolKind::Interface => ViaTrait::Project(t),
            _ => ViaTrait::Foreign,
        })
    }

    /// Reports one impl item.
    fn impl_member(&mut self, ctx: &ImplCtx, i: &syn::ItemImpl, item: &syn::ImplItem) {
        match item {
            syn::ImplItem::Fn(f) => self.impl_fn(ctx, f),
            syn::ImplItem::Const(c) if i.trait_.is_none() => {
                let name = c.ident.to_string();
                let mut ids: Vec<&str> = ctx.parts.iter().map(String::as_str).collect();
                ids.push(&name);
                let id = symbol_id(&ctx.module, &ids, SymbolKind::Const);
                let visibility = self.member_visibility(ctx, vis(&c.vis));
                self.declare(Symbol {
                    id,
                    kind: SymbolKind::Const,
                    visibility,
                    owner: ctx.owner.as_ref().map(|o| o.id.clone()),
                    span: span_of(self.src, c),
                    extent: Some(extent_of(self.src, c)),
                    doc: doc_of(&c.attrs),
                    name,
                    ..self.blank()
                });
            }
            _ => {}
        }
    }

    fn impl_fn(&mut self, ctx: &ImplCtx, f: &syn::ImplItemFn) {
        let name = f.sig.ident.to_string();
        let mut parts = ctx.parts.clone();
        parts.push(name.clone());
        let ids: Vec<&str> = parts.iter().map(String::as_str).collect();
        let id = symbol_id(&ctx.module, &ids, SymbolKind::Method);
        let doc = doc_of(&f.attrs).or_else(|| self.inherited_doc(ctx, &name));
        let visibility = self.member_visibility(ctx, vis(&f.vis));
        let implements = self.implemented(ctx, &name).into_iter().collect();
        self.declare(Symbol {
            id: id.clone(),
            kind: SymbolKind::Method,
            visibility,
            owner: ctx.owner.as_ref().map(|o| o.id.clone()),
            span: span_of(self.src, f),
            extent: Some(extent_of(self.src, f)),
            doc,
            name,
            implements,
            ..self.blank()
        });
        let home = Home {
            kind: SymbolKind::Method,
            module_path: ctx.module.clone(),
            parts,
            cx: TyCx {
                module: ctx.m,
                self_ty: ctx.owner.clone(),
                generics: generics_of(&f.sig.generics, Some(&ctx.generics)),
            },
        };
        let role = Role {
            implementation: ctx.via.is_some(),
            constructs: ctx
                .owner
                .as_ref()
                .is_some_and(|o| constructs(&f.sig, &o.name)),
        };
        self.summarize(&id, &home, &f.sig, &f.block, (None, role));
    }

    /// The method of the project trait that an impl method implements.
    fn implemented(&self, ctx: &ImplCtx, name: &str) -> Option<String> {
        let Some(ViaTrait::Project(t)) = &ctx.via else {
            return None;
        };
        self.idx
            .trait_methods
            .get(&t.id)?
            .get(name)
            .map(|m| m.id.clone())
    }

    /// A trait impl method without docs of its own shows the documentation of
    /// the trait's method, as rustdoc does.
    fn inherited_doc(&self, ctx: &ImplCtx, name: &str) -> Option<String> {
        let Some(ViaTrait::Project(t)) = &ctx.via else {
            return None;
        };
        let method = self.idx.trait_methods.get(&t.id)?.get(name)?;
        self.idx.trait_docs.get(&method.id).cloned()
    }

    /// Trait impl members are as visible as the trait and the type allow;
    /// inherent members as visible as written, capped by the type.
    fn member_visibility(&self, ctx: &ImplCtx, written: Visibility) -> Visibility {
        if !self.idx.is_library(ctx.m) {
            return Visibility::Private;
        }
        let base = match &ctx.via {
            Some(ViaTrait::Project(t)) => self.idx.visibility(t.vis, t.module, &t.id),
            Some(ViaTrait::Foreign) => Visibility::Public,
            None => written,
        };
        ctx.owner_vis.map_or(base, |o| cap(base, o))
    }

    fn item_macro(&mut self, mac: &syn::ItemMacro) {
        if mac.mac.path.is_ident("macro_rules") {
            self.stats.defines = true;
        } else if !mac.mac.path.is_ident("include") {
            self.stats.unread += 1;
        }
    }
}

/// A reference already reported: kind, holder, target, resolution and place.
type SeenReference = (
    ReferenceKind,
    String,
    String,
    Resolution,
    (u32, u32, u32, u32),
);

/// What macros kept from the analysis in one file.
#[derive(Default)]
pub struct MacroStats {
    /// The file defines `macro_rules!` macros.
    pub defines: bool,
    /// Invocations that were not read: item position, or arguments that are
    /// not expressions.
    pub unread: u32,
}

/// What a function is for, as far as the language says: a method of a trait
/// impl, or an associated function that builds its owner.
#[derive(Clone, Default)]
struct Role {
    implementation: bool,
    constructs: bool,
}

enum Shape<'a> {
    Struct(&'a syn::Fields),
    Enum(&'a syn::ItemEnum),
    Plain,
}

struct Owner {
    m: ModId,
    id: String,
    name: String,
    module: String,
    visibility: Visibility,
}

struct ImplCtx {
    m: ModId,
    module: String,
    parts: Vec<String>,
    owner: Option<Sym>,
    via: Option<ViaTrait>,
    generics: Generics,
    owner_vis: Option<Visibility>,
}

/// The more restricted of two visibilities.
/// The fragment of one file, with what its macros kept from the analysis:
/// every module that lives in `file` of the project.
pub fn fragment(idx: &Index, file: usize) -> (Fragment, MacroStats) {
    let src = &idx.tree.files[file];
    let mut out = Extractor {
        idx,
        src,
        frag: Fragment {
            file: FileInfo {
                path: src.rel.clone(),
                stem: None,
                syntactic: false,
                attributes: Default::default(),
            },
            ..Fragment::default()
        },
        seen: HashSet::new(),
        stats: MacroStats::default(),
    };
    for (m, module) in idx.tree.mods.iter().enumerate() {
        if module.file == file {
            out.module(m);
        }
    }
    for symbol in &mut out.frag.symbols {
        if let Some(traits) = idx.implementing.get(&symbol.id) {
            symbol.implements = traits.clone();
        }
    }
    out.frag.comments = comments::scan(&src.text, &out.frag.symbols);
    comments::widen_extents(&src.text, &out.frag.comments, &mut out.frag.symbols);
    (out.frag, out.stats)
}

fn cap(a: Visibility, b: Visibility) -> Visibility {
    if rank(a) >= rank(b) { a } else { b }
}

fn rank(v: Visibility) -> u8 {
    match v {
        Visibility::Public => 0,
        Visibility::Internal => 1,
        Visibility::Private => 2,
    }
}

fn node_key(node: &Node) -> String {
    match node {
        Node::Module(path) => format!("module:{path}"),
        Node::Symbol(id) => format!("symbol:{id}"),
    }
}
