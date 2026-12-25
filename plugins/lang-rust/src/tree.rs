//! The syntax tree of a file in the envelope every code host gives: the nodes
//! `syn::visit` walks, and the strings of the tokens it does not.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    ops::Range,
};

use lighthouse_protocol::{Fragment, Mapping, ReferenceKind, Source, TextOffsets, pointer_child};
use proc_macro2::{Ident, Span, TokenStream, TokenTree};
use serde::Serialize;
use syn::visit::{self, Visit};

use crate::{extent::ident_span, macros, project::SourceFile};

struct Walk<'a> {
    file: &'a SourceFile,
    /// What each call calls, by where the name of the callee starts.
    calls: HashMap<(u32, u32), &'a str>,
    open: Vec<Open>,
    mapping: BTreeMap<String, Mapping>,
    /// Where each string given so far starts.
    strings: BTreeSet<usize>,
    lost: Option<String>,
}

/// A node the walk is inside of.
struct Open {
    node: Node,
    pointer: String,
    /// What is walked now are arguments of the node.
    into_arguments: bool,
}

#[derive(Serialize)]
struct Node {
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    arguments: Vec<Node>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Node>,
}

/// How the host writes a string literal or doc comment.
struct Written {
    /// What the program reads: `syn`'s value, with the line ends of a raw
    /// string as `rustc` reads them, which `syn` keeps as written.
    text: String,
    /// Where the content lies in the token, without quotes or comment marks.
    content: Range<usize>,
    /// The bytes of the token that stand for each character of the text.
    places: Vec<Range<usize>>,
}

/// One method of the visitor for each kind of node of the tree. A kind with
/// none hangs its children on its parent, as the enums over these do.
macro_rules! nodes {
    ($($visit:ident $node:ident),* $(,)?) => {
        $(fn $visit(&mut self, node: &'ast syn::$node) {
            self.node(stringify!($node), |walk| visit::$visit(walk, node));
        })*
    };
}

impl Walk<'_> {
    fn top(&mut self) -> &mut Open {
        self.open.last_mut().expect("the file stays open")
    }

    fn arguments<'e>(&mut self, arguments: impl IntoIterator<Item = &'e syn::Expr>) {
        self.top().into_arguments = true;
        for argument in arguments {
            self.visit_expr(argument);
        }
        self.top().into_arguments = false;
    }

    fn target(&self, name: &Ident) -> Option<String> {
        let at = ident_span(self.file, name).start;
        self.calls.get(&(at.line, at.col)).map(|&to| to.to_owned())
    }

    fn called(&self, function: &syn::Expr) -> Option<String> {
        match function {
            syn::Expr::Path(path) => self.target(&path.path.segments.last()?.ident),
            syn::Expr::Paren(paren) => self.called(&paren.expr),
            _ => None,
        }
    }

    /// The strings among `tokens` that are not yet in the tree.
    fn tokens(&mut self, tokens: TokenStream) {
        for tree in tokens {
            match tree {
                TokenTree::Group(group) => self.tokens(group.stream()),
                TokenTree::Literal(literal) => {
                    let lit = syn::Lit::new(literal);
                    if matches!(
                        lit,
                        syn::Lit::Str(_) | syn::Lit::ByteStr(_) | syn::Lit::CStr(_)
                    ) {
                        self.visit_lit(&lit);
                    }
                }
                _ => {}
            }
        }
    }

    /// A string or doc comment at `span` whose value `syn` reads as `value`:
    /// its node, with the value as text when it is text.
    fn string(&mut self, kind: &'static str, span: Span, value: Vec<u8>) {
        let (start, end) = (span.start(), span.end());
        let bounds = self
            .file
            .offset(start.line, start.column)
            .zip(self.file.offset(end.line, end.column))
            .and_then(|(start, end)| Some((start, end, self.file.text.get(start..end)?)));
        let Some((start, end, written)) = bounds else {
            self.lose(start.line);
            return;
        };
        if !self.strings.insert(start) {
            return;
        }
        self.node(kind, |walk| {
            let pointer = walk.top().pointer.clone();
            let mut node = Mapping {
                range: Some([start as u32, end as u32]),
                ..Mapping::default()
            };
            if let Ok(value) = String::from_utf8(value) {
                let Some(written) = Written::read(written, &value) else {
                    walk.lose(span.start().line);
                    return;
                };
                let content = written.content.start + start..written.content.end + start;
                let mut entry = Mapping {
                    range: Some([content.start as u32, content.end as u32]),
                    ..Mapping::default()
                };
                if written.text.is_empty() {
                    entry.range = Some([content.start as u32; 2]);
                } else if walk.file.text[content] != written.text {
                    entry.text_map = written.offsets_from(start).text_map(&written.text);
                }
                let text = pointer_child(&pointer, "text");
                node.text_pointer = Some(text.clone());
                walk.mapping.insert(text, entry);
                walk.top().node.text = Some(written.text);
            }
            walk.mapping.insert(pointer, node);
        });
    }

    /// Hangs a node of `kind` on the one the walk is inside of, and walks
    /// what it holds inside it.
    fn node(&mut self, kind: &'static str, walk: impl FnOnce(&mut Self)) {
        let parent = self.top();
        let (list, key) = if parent.into_arguments {
            (&parent.node.arguments, "arguments")
        } else {
            (&parent.node.children, "children")
        };
        let pointer = pointer_child(
            &pointer_child(&parent.pointer, key),
            &list.len().to_string(),
        );
        self.open.push(Open::new(kind, pointer));
        walk(self);
        let Some(done) = self.open.pop() else { return };
        let parent = self.top();
        if parent.into_arguments {
            parent.node.arguments.push(done.node);
        } else {
            parent.node.children.push(done.node);
        }
    }

    fn lose(&mut self, line: usize) {
        self.lost
            .get_or_insert_with(|| format!("the string at line {line} is not in the text"));
    }
}

impl<'ast> Visit<'ast> for Walk<'_> {
    nodes!(
        visit_abi Abi, visit_arm Arm, visit_assoc_const AssocConst, visit_assoc_type AssocType,
        visit_attribute Attribute, visit_bare_fn_arg BareFnArg,
        visit_bare_variadic BareVariadic, visit_block Block,
        visit_bound_lifetimes BoundLifetimes, visit_const_param ConstParam,
        visit_constraint Constraint, visit_expr_array ExprArray, visit_expr_assign ExprAssign,
        visit_expr_async ExprAsync, visit_expr_await ExprAwait, visit_expr_binary ExprBinary,
        visit_expr_block ExprBlock, visit_expr_break ExprBreak, visit_expr_cast ExprCast,
        visit_expr_closure ExprClosure, visit_expr_const ExprConst,
        visit_expr_continue ExprContinue, visit_expr_field ExprField,
        visit_expr_for_loop ExprForLoop, visit_expr_group ExprGroup, visit_expr_if ExprIf,
        visit_expr_index ExprIndex, visit_expr_infer ExprInfer, visit_expr_let ExprLet,
        visit_expr_loop ExprLoop, visit_expr_match ExprMatch, visit_expr_paren ExprParen,
        visit_expr_path ExprPath, visit_expr_range ExprRange,
        visit_expr_raw_addr ExprRawAddr, visit_expr_reference ExprReference,
        visit_expr_repeat ExprRepeat, visit_expr_return ExprReturn,
        visit_expr_struct ExprStruct, visit_expr_try ExprTry,
        visit_expr_try_block ExprTryBlock, visit_expr_tuple ExprTuple,
        visit_expr_unary ExprUnary, visit_expr_unsafe ExprUnsafe, visit_expr_while ExprWhile,
        visit_expr_yield ExprYield, visit_field Field, visit_field_pat FieldPat,
        visit_field_value FieldValue, visit_foreign_item_fn ForeignItemFn,
        visit_foreign_item_static ForeignItemStatic, visit_foreign_item_type ForeignItemType,
        visit_generics Generics, visit_impl_item_const ImplItemConst,
        visit_impl_item_fn ImplItemFn, visit_impl_item_type ImplItemType,
        visit_index Index, visit_item_const ItemConst, visit_item_enum ItemEnum,
        visit_item_extern_crate ItemExternCrate, visit_item_fn ItemFn,
        visit_item_foreign_mod ItemForeignMod, visit_item_impl ItemImpl,
        visit_item_mod ItemMod, visit_item_static ItemStatic, visit_item_struct ItemStruct,
        visit_item_trait ItemTrait, visit_item_trait_alias ItemTraitAlias,
        visit_item_type ItemType, visit_item_union ItemUnion, visit_item_use ItemUse,
        visit_label Label, visit_lifetime Lifetime, visit_lifetime_param LifetimeParam,
        visit_lit_bool LitBool, visit_lit_byte LitByte, visit_lit_char LitChar,
        visit_lit_float LitFloat, visit_lit_int LitInt, visit_local Local,
        visit_local_init LocalInit, visit_meta_name_value MetaNameValue,
        visit_pat_ident PatIdent, visit_pat_or PatOr, visit_pat_paren PatParen,
        visit_pat_reference PatReference, visit_pat_rest PatRest, visit_pat_slice PatSlice,
        visit_pat_struct PatStruct, visit_pat_tuple PatTuple,
        visit_pat_tuple_struct PatTupleStruct, visit_pat_type PatType, visit_pat_wild PatWild,
        visit_path Path, visit_path_segment PathSegment,
        visit_precise_capture PreciseCapture, visit_predicate_lifetime PredicateLifetime,
        visit_predicate_type PredicateType, visit_qself QSelf, visit_receiver Receiver,
        visit_signature Signature, visit_stmt_macro StmtMacro, visit_trait_bound TraitBound,
        visit_trait_item_const TraitItemConst, visit_trait_item_fn TraitItemFn,
        visit_trait_item_type TraitItemType, visit_type_array TypeArray,
        visit_type_bare_fn TypeBareFn, visit_type_group TypeGroup,
        visit_type_impl_trait TypeImplTrait, visit_type_infer TypeInfer,
        visit_type_never TypeNever, visit_type_param TypeParam, visit_type_paren TypeParen,
        visit_type_path TypePath, visit_type_ptr TypePtr,
        visit_type_reference TypeReference, visit_type_slice TypeSlice,
        visit_type_trait_object TypeTraitObject, visit_type_tuple TypeTuple,
        visit_use_glob UseGlob, visit_use_group UseGroup, visit_use_name UseName,
        visit_use_path UsePath, visit_use_rename UseRename, visit_variadic Variadic,
        visit_variant Variant, visit_vis_restricted VisRestricted,
        visit_where_clause WhereClause,
    );

    fn visit_ident(&mut self, ident: &'ast Ident) {
        self.node("Ident", |walk| {
            walk.top().node.name = Some(ident.to_string());
        });
    }

    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        self.node("ExprCall", |walk| {
            walk.top().node.to = walk.called(&call.func);
            call.attrs.iter().for_each(|a| walk.visit_attribute(a));
            walk.visit_expr(&call.func);
            walk.arguments(&call.args);
        });
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        self.node("ExprMethodCall", |walk| {
            walk.top().node.to = walk.target(&call.method);
            call.attrs.iter().for_each(|a| walk.visit_attribute(a));
            walk.visit_expr(&call.receiver);
            walk.visit_ident(&call.method);
            if let Some(turbofish) = &call.turbofish {
                walk.visit_angle_bracketed_generic_arguments(turbofish);
            }
            walk.arguments(&call.args);
        });
    }

    fn visit_macro(&mut self, mac: &'ast syn::Macro) {
        self.node("Macro", |walk| {
            walk.visit_path(&mac.path);
            if let Some(arguments) = macros::arguments(mac) {
                walk.arguments(&arguments);
            }
            // What the arguments did not take: every string, when the tokens
            // are no expressions.
            walk.tokens(mac.tokens.clone());
        });
    }

    fn visit_meta_list(&mut self, list: &'ast syn::MetaList) {
        self.node("MetaList", |walk| {
            walk.visit_path(&list.path);
            walk.tokens(list.tokens.clone());
        });
    }

    fn visit_lit_str(&mut self, lit: &'ast syn::LitStr) {
        self.string("LitStr", lit.span(), lit.value().into_bytes());
    }

    fn visit_lit_byte_str(&mut self, lit: &'ast syn::LitByteStr) {
        self.string("LitByteStr", lit.span(), lit.value());
    }

    fn visit_lit_cstr(&mut self, lit: &'ast syn::LitCStr) {
        self.string("LitCStr", lit.span(), lit.value().into_bytes());
    }

    // What `syn` parses into no node keeps its tokens.
    fn visit_expr(&mut self, expr: &'ast syn::Expr) {
        match expr {
            syn::Expr::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_expr(self, expr),
        }
    }

    fn visit_item(&mut self, item: &'ast syn::Item) {
        match item {
            syn::Item::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_item(self, item),
        }
    }

    fn visit_foreign_item(&mut self, item: &'ast syn::ForeignItem) {
        match item {
            syn::ForeignItem::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_foreign_item(self, item),
        }
    }

    fn visit_impl_item(&mut self, item: &'ast syn::ImplItem) {
        match item {
            syn::ImplItem::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_impl_item(self, item),
        }
    }

    fn visit_trait_item(&mut self, item: &'ast syn::TraitItem) {
        match item {
            syn::TraitItem::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_trait_item(self, item),
        }
    }

    fn visit_type(&mut self, ty: &'ast syn::Type) {
        match ty {
            syn::Type::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_type(self, ty),
        }
    }

    fn visit_pat(&mut self, pat: &'ast syn::Pat) {
        match pat {
            syn::Pat::Verbatim(tokens) => self.tokens(tokens.clone()),
            _ => visit::visit_pat(self, pat),
        }
    }
}

impl Open {
    fn new(kind: &'static str, pointer: String) -> Self {
        Self {
            node: Node {
                kind,
                name: None,
                text: None,
                to: None,
                arguments: Vec::new(),
                children: Vec::new(),
            },
            pointer,
            into_arguments: false,
        }
    }
}

impl Written {
    /// Reads how `token` writes `value`; `None` when it does not.
    fn read(token: &str, value: &str) -> Option<Self> {
        let (content, raw) = if token.starts_with("//") {
            (3..token.trim_end_matches('\r').len(), true)
        } else if token.starts_with("/*") {
            (3..token.len().checked_sub(2)?, true)
        } else {
            let open = token.find('"')?;
            (open + 1..token.rfind('"')?, token[..open].contains('r'))
        };
        let text = if raw {
            value.replace("\r\n", "\n")
        } else {
            value.to_owned()
        };
        let source = token.get(..content.end)?;
        let mut at = content.start;
        let mut places = Vec::new();
        for ch in text.chars() {
            let mut from = None;
            // The bytes of the character, which a byte string may write one
            // escape at a time.
            let mut wanted = ch.len_utf8();
            while wanted > 0 {
                if !raw {
                    at = continued(source, at);
                }
                let rest = source.get(at..)?;
                let (width, gives) = if !raw && rest.starts_with('\\') {
                    escape(rest, ch)?
                } else if ch == '\n' && rest.starts_with("\r\n") {
                    (2, 1)
                } else if rest.starts_with(ch) {
                    (ch.len_utf8(), ch.len_utf8())
                } else {
                    return None;
                };
                from.get_or_insert(at);
                at += width;
                wanted = wanted.checked_sub(gives)?;
            }
            places.push(from?..at);
        }
        let end = if raw { at } else { continued(source, at) };
        (end == content.end).then_some(Self {
            text,
            content,
            places,
        })
    }

    /// The offsets of the text of a token that starts at `start` of the host.
    fn offsets_from(&self, start: usize) -> TextOffsets {
        let mut offsets = TextOffsets::with_capacity(self.text.len());
        for (ch, place) in self.text.chars().zip(&self.places) {
            offsets.push(ch, start + place.start, start + place.end);
        }
        offsets
    }
}

/// The syntax tree of `file`, whose calls name what the references of
/// `fragment` call. An error is a string or comment the file does not hold
/// where the parser says.
pub(crate) fn of(file: &SourceFile, fragment: &Fragment) -> Result<Source, String> {
    let calls = fragment
        .references
        .iter()
        .flat_map(|holder| &holder.references)
        .filter(|reference| reference.kind == ReferenceKind::Call)
        .map(|reference| {
            let at = reference.span.start;
            ((at.line, at.col), reference.to.as_str())
        })
        .collect();
    let mut walk = Walk {
        file,
        calls,
        open: vec![Open::new("File", String::new())],
        mapping: BTreeMap::new(),
        strings: BTreeSet::new(),
        lost: None,
    };
    walk.visit_file(&file.ast);
    if let Some(lost) = walk.lost {
        return Err(lost);
    }
    let root = walk.open.pop().map(|open| open.node);
    Ok(Source {
        path: file.rel.clone(),
        ast: serde_json::value::to_raw_value(&root).map_err(|e| e.to_string())?,
        mapping: walk.mapping,
    })
}

/// Where the text goes on at `at`: past a `\` that ends a line and the space
/// that starts the next, which stand for nothing.
fn continued(source: &str, mut at: usize) -> usize {
    while let Some(rest) = source.get(at..)
        && (rest.starts_with("\\\n") || rest.starts_with("\\\r\n"))
    {
        let after = rest[1..].trim_start_matches([' ', '\t', '\r', '\n']);
        at += rest.len() - after.len();
    }
    at
}

/// How long the escape that starts `rest` is, and how many bytes of the
/// character `ch` it gives.
fn escape(rest: &str, ch: char) -> Option<(usize, usize)> {
    Some(match rest.as_bytes().get(1)? {
        b'x' => (4, 1),
        b'u' => (rest.find('}')? + 1, ch.len_utf8()),
        _ => (2, 1),
    })
}
