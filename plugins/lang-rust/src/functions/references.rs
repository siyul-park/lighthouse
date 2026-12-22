//! What a call, a path or a field access denotes: the receiver types that are
//! syntactically known and the targets they lead to.

use super::{flow::peel, *};

impl Walker<'_> {
    pub(super) fn expr_hint(&self, e: &Expr) -> Option<Sym> {
        match e {
            Expr::Path(p) if p.qself.is_none() => {
                let ident = p.path.get_ident()?;
                self.local(&ident.to_string()).cloned().flatten()
            }
            Expr::Reference(r) => self.expr_hint(&r.expr),
            Expr::Paren(p) => self.expr_hint(&p.expr),
            Expr::Group(g) => self.expr_hint(&g.expr),
            Expr::Unary(u) if matches!(u.op, UnOp::Deref(_)) => self.expr_hint(&u.expr),
            Expr::Cast(c) => self.idx.type_sym(&c.ty, &self.cx),
            Expr::Field(f) => {
                let owner = self.expr_hint(&f.base)?;
                let Member::Named(name) = &f.member else {
                    return None;
                };
                let field = self.idx.field(&owner, &name.to_string())?;
                self.idx.type_sym(&field.ty, &field.cx)
            }
            Expr::MethodCall(m) => self.method_hint(m, false),
            Expr::Call(c) => self.call_hint(c, false),
            Expr::Struct(s) => self.struct_hint(s),
            Expr::Try(t) => self.try_hint(&t.expr),
            Expr::Await(a) => self.expr_hint(&a.base),
            _ => None,
        }
    }

    fn method_hint(&self, m: &ExprMethodCall, unwrap: bool) -> Option<Sym> {
        let recv = self.expr_hint(&m.receiver)?;
        let id = self.idx.method(&recv, &m.method.to_string())?;
        self.idx.return_sym(&id, unwrap)
    }

    fn call_hint(&self, c: &ExprCall, unwrap: bool) -> Option<Sym> {
        let Expr::Path(p) = &*c.func else {
            return None;
        };
        match self.hit(&p.path, Ns::Value) {
            Hit::Item(sym) => match sym.kind {
                SymbolKind::Function => self.idx.return_sym(&sym.id, unwrap),
                SymbolKind::Type if !unwrap => Some(sym),
                SymbolKind::Variant if !unwrap => self.idx.variant_owner.get(&sym.id).cloned(),
                _ => None,
            },
            Hit::Assoc(sym, name) => {
                let id = self.idx.method(&sym, &name)?;
                self.idx.return_sym(&id, unwrap)
            }
            _ => None,
        }
    }

    fn struct_hint(&self, s: &ExprStruct) -> Option<Sym> {
        match self.hit(&s.path, Ns::Type) {
            Hit::Item(sym) if sym.kind == SymbolKind::Type => Some(sym),
            Hit::Item(sym) if sym.kind == SymbolKind::Variant => {
                self.idx.variant_owner.get(&sym.id).cloned()
            }
            _ => None,
        }
    }

    fn try_hint(&self, inner: &Expr) -> Option<Sym> {
        match inner {
            Expr::Await(a) => self.try_hint(&a.base),
            Expr::Call(c) => self.call_hint(c, true),
            Expr::MethodCall(m) => self.method_hint(m, true),
            _ => None,
        }
    }
}

impl Walker<'_> {
    pub(super) fn call(&mut self, c: &ExprCall) {
        let mut stated = self.arguments(c.args.iter());
        stated.append(&mut self.joined);
        if matches!(peel(&c.func), Expr::Call(_)) {
            self.joined = stated;
        } else {
            self.args = stated;
        }
        self.call_target_recorded(c);
        self.args.clear();
        self.joined.clear();
        for arg in &c.args {
            self.visit_expr(arg);
        }
    }

    /// The arguments of a call as the host reads them: whether each is a
    /// literal, and the span of a closure.
    fn arguments<'e>(&self, args: impl Iterator<Item = &'e Expr>) -> Vec<Argument> {
        args.map(|a| Argument {
            parameter: None,
            constant: is_literal(a),
            function: match peel(a) {
                Expr::Closure(c) => Some(crate::extent::span_of(self.file, c)),
                _ => None,
            },
        })
        .collect()
    }

    fn call_target_recorded(&mut self, c: &ExprCall) {
        if let Expr::Path(p) = &*c.func {
            let hit = self.hit(&p.path, Ns::Value);
            if let Some((kind, id)) = self.call_target(&hit) {
                let recursive = kind == ReferenceKind::Call && id == self.id;
                self.bind_arguments(&id, c.args.len(), false);
                if let Some(at) = last_ident(&p.path) {
                    self.add(kind, id, at);
                }
                if recursive {
                    self.event(FlowKind::Recursion);
                }
            } else if let Some(at) = last_ident(&p.path) {
                match &hit {
                    _ if p.qself.is_some() => self.outside_qself(at),
                    Hit::Assoc(owner, name) => self.outside_assoc(owner, name, at),
                    Hit::Unknown => self.outside_call(&p.path),
                    _ => {}
                }
            }
            self.visit_path(&p.path);
        } else {
            self.visit_expr(&c.func);
        }
    }

    /// Names, on the first `own` arguments of the call being recorded, the
    /// parameter of the function `id` each is bound to. A method call passes
    /// no receiver.
    fn bind_arguments(&mut self, id: &str, own: usize, method: bool) {
        let Some(sig) = self.idx.sigs.get(id) else {
            return;
        };
        let given = usize::from(method && sig.receiver);
        for (argument, name) in self
            .args
            .iter_mut()
            .take(own)
            .zip(sig.params.iter().skip(given))
        {
            argument.parameter.clone_from(name);
        }
    }

    /// A call of a path that no declaration of the project answers, stated as
    /// written. A name whose last segment starts with a capital is the
    /// constructor of a type or a variant, not a call of a function: the Rust
    /// API guidelines name types and variants in UpperCamelCase and functions in
    /// snake_case (RFC 430), so `Some(x)` and `Point(1, 2)` build values.
    fn outside_call(&mut self, path: &syn::Path) {
        let Some(at) = last_ident(path) else {
            return;
        };
        if at.to_string().starts_with(char::is_uppercase) {
            return;
        }
        self.outside_path(path, "");
    }

    /// A call written `<T as Trait>::f()` names a function by its last segment
    /// alone: the type is not the project's to say.
    fn outside_qself(&mut self, at: &syn::Ident) {
        self.record_outside(at.to_string(), Resolution::Unresolved, false, at);
    }

    /// A macro invocation names a macro, whoever declares it; the `!` is part of
    /// the name.
    pub(super) fn macro_call(&mut self, path: &syn::Path) {
        self.outside_path(path, "!");
    }

    /// Records the call of `path` with `suffix` after its last segment. Its
    /// first segment is what a `use` binds it to; a path that then leaves the
    /// project (the standard library or a dependency, as the resolver says) is
    /// `external` and `syntactic`, any other is `unresolved`.
    fn outside_path(&mut self, path: &syn::Path, suffix: &str) {
        let Some(at) = last_ident(path) else {
            return;
        };
        let segs: Vec<String> = path
            .segments
            .iter()
            .map(|s| s.ident.to_string().trim_start_matches("r#").to_owned())
            .collect();
        let written = self.idx.written(self.cx.module, &segs, &self.extra);
        let leaves = written.leaves && self.cx.generics.get(&segs[0]).is_none();
        let mut path = written.path;
        if let Some(last) = path.last_mut() {
            last.push_str(suffix);
        }
        let resolution = if leaves {
            Resolution::Syntactic
        } else {
            Resolution::Unresolved
        };
        self.record_outside(path.join("::"), resolution, leaves, at);
    }

    /// An associated item of a type of the project that nothing indexed answers
    /// (a derived or generated function): named by its owner, never external.
    fn outside_assoc(&mut self, owner: &Sym, name: &str, at: &syn::Ident) {
        let owner = owner.id.split('#').next().unwrap_or(&owner.id);
        self.record_outside(
            format!("{owner}::{name}"),
            Resolution::Unresolved,
            false,
            at,
        );
    }

    fn call_target(&self, hit: &Hit) -> Option<(ReferenceKind, String)> {
        match hit {
            Hit::Item(sym) => match sym.kind {
                SymbolKind::Function => Some((ReferenceKind::Call, sym.id.clone())),
                SymbolKind::Type | SymbolKind::Variant | SymbolKind::Const | SymbolKind::Var => {
                    Some((plain(sym.kind), sym.id.clone()))
                }
                _ => None,
            },
            Hit::Assoc(sym, name) => self.assoc_target(sym, name, ReferenceKind::Call),
            Hit::Nested(id) => Some((ReferenceKind::Call, id.clone())),
            Hit::Local | Hit::Unknown => None,
        }
    }

    fn assoc_target(
        &self,
        sym: &Sym,
        name: &str,
        method_kind: ReferenceKind,
    ) -> Option<(ReferenceKind, String)> {
        if let Some(id) = self.idx.method(sym, name) {
            return Some((method_kind, id));
        }
        let id = self.idx.assoc_const(sym, name)?;
        Some((ReferenceKind::Read, id))
    }

    pub(super) fn method_call(&mut self, m: &ExprMethodCall) {
        let name = m.method.to_string();
        self.args = self.arguments(m.args.iter());
        let receiver = self.expr_hint(&m.receiver);
        match receiver
            .as_ref()
            .and_then(|recv| self.idx.method(recv, &name))
        {
            Some(id) => {
                let recursive = id == self.id;
                self.bind_arguments(&id, m.args.len(), true);
                self.add(ReferenceKind::Call, id, &m.method);
                if recursive {
                    self.event(FlowKind::Recursion);
                }
            }
            None => {
                if receiver.is_none() {
                    self.may_reference(&m.method);
                }
                // The method of a value whose type is not known to the project
                // is stated by its name alone.
                self.record_outside(name, Resolution::Unresolved, false, &m.method);
            }
        }
        self.args.clear();
        self.visit_expr(&m.receiver);
        if let Some(turbofish) = &m.turbofish {
            self.visit_angle_bracketed_generic_arguments(turbofish);
        }
        for arg in &m.args {
            self.visit_expr(arg);
        }
    }

    /// A method call on a value of unknown type may reach any inherent method
    /// of that name in the crate. Such candidates are recorded as heuristic
    /// references, never as calls, so a rule counting callers does not mistake
    /// a method with an unseen caller for an unused one. A name shared by more
    /// than a few methods says nothing and is skipped; a `pub` method is
    /// guessed at a wider limit, since only tests that exercise it matter.
    fn may_reference(&mut self, at: &syn::Ident) {
        let name = at.to_string();
        let name = name.as_str();
        let crates = &self.idx.tree.crates;
        let krate = self.idx.tree.mods[self.cx.module].krate;
        let mut private = Vec::new();
        let mut public = Vec::new();
        for (id, module, is_public) in self.idx.inherent_methods.get(name).into_iter().flatten() {
            let other = self.idx.tree.mods[*module].krate;
            // An integration test is a crate of its own, in the package of the
            // library it exercises.
            if *is_public && crates[other].package == crates[krate].package && *id != self.id {
                public.push(id.clone());
            } else if !is_public && other == krate {
                private.push(id.clone());
            }
        }
        let guesses = [
            (private, MAX_GUESSED_CANDIDATES),
            (public, MAX_GUESSED_PUBLIC_CANDIDATES),
        ];
        for (ids, limit) in guesses {
            if ids.len() > limit {
                continue;
            }
            for id in ids {
                self.record(ReferenceKind::Read, id, Resolution::Heuristic, at);
            }
        }
    }

    pub(super) fn path_value(&mut self, p: &ExprPath) {
        if p.qself.is_none() {
            let written = std::mem::take(&mut self.assigned);
            let hit = self.hit(&p.path, Ns::Value);
            if let Some((kind, id)) = self.value_target(&hit)
                && let Some(at) = last_ident(&p.path)
            {
                let kind = if written && kind == ReferenceKind::Read {
                    ReferenceKind::Write
                } else {
                    kind
                };
                self.add(kind, id, at);
            }
        }
        visit::visit_expr_path(self, p);
    }

    fn value_target(&self, hit: &Hit) -> Option<(ReferenceKind, String)> {
        match hit {
            Hit::Item(sym) if sym.kind != SymbolKind::Test => {
                Some((plain(sym.kind), sym.id.clone()))
            }
            Hit::Assoc(sym, name) => self.assoc_target(sym, name, ReferenceKind::Read),
            Hit::Nested(id) => Some((ReferenceKind::Read, id.clone())),
            _ => None,
        }
    }

    pub(super) fn struct_literal(&mut self, s: &ExprStruct) {
        match self.hit(&s.path, Ns::Type) {
            Hit::Item(sym) if sym.kind == SymbolKind::Type => {
                if let Some(at) = last_ident(&s.path) {
                    self.add(ReferenceKind::Type, sym.id.clone(), at);
                }
                for field in &s.fields {
                    let Member::Named(name) = &field.member else {
                        continue;
                    };
                    if let Some(found) = self.idx.field(&sym, &name.to_string()) {
                        let id = found.id.clone();
                        self.add(ReferenceKind::Read, id, name);
                    }
                }
            }
            Hit::Item(sym) if sym.kind == SymbolKind::Variant => {
                if let Some(at) = last_ident(&s.path) {
                    self.add(ReferenceKind::Type, sym.id.clone(), at);
                }
            }
            _ => {}
        }
        visit::visit_expr_struct(self, s);
    }

    pub(super) fn field_access(&mut self, f: &syn::ExprField) {
        let written = std::mem::take(&mut self.assigned);
        if let (Some(owner), Member::Named(name)) = (self.expr_hint(&f.base), &f.member)
            && let Some(found) = self.idx.field(&owner, &name.to_string())
        {
            let id = found.id.clone();
            let kind = if written {
                ReferenceKind::Write
            } else {
                ReferenceKind::Read
            };
            self.add(kind, id, name);
        }
        visit::visit_expr_field(self, f);
    }

    /// The callee when the body is one call that passes the receiver and every
    /// parameter on, in order.
    pub(super) fn forwards(&self, sig: &syn::Signature, block: &Block) -> Option<String> {
        let [Stmt::Expr(expr, _)] = block.stmts.as_slice() else {
            return None;
        };
        let expr = match expr {
            Expr::Return(r) => r.expr.as_deref()?,
            other => other,
        };
        let names = parameter_names(sig)?;
        let receiver = has_receiver(sig);
        match expr {
            Expr::MethodCall(m) if receiver => {
                if !is_self(&m.receiver) || !same_names(&names, m.args.iter(), 0) {
                    return None;
                }
                let recv = self.cx.self_ty.clone()?;
                self.idx.method(&recv, &m.method.to_string())
            }
            Expr::Call(c) => {
                let skip = usize::from(receiver);
                if receiver && !c.args.first().is_some_and(is_self) {
                    return None;
                }
                if !same_names(&names, c.args.iter().skip(skip), 0) {
                    return None;
                }
                let Expr::Path(p) = &*c.func else {
                    return None;
                };
                let hit = self.hit(&p.path, Ns::Value);
                match self.call_target(&hit)? {
                    (ReferenceKind::Call, id) => Some(id),
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// A literal, possibly negated: a value the source states.
fn is_literal(e: &Expr) -> bool {
    match peel(e) {
        Expr::Lit(_) => true,
        Expr::Unary(u) => matches!(u.op, UnOp::Neg(_)) && matches!(peel(&u.expr), Expr::Lit(_)),
        _ => false,
    }
}

fn has_receiver(sig: &syn::Signature) -> bool {
    sig.receiver().is_some()
}

fn is_self(e: &Expr) -> bool {
    matches!(peel(e), Expr::Path(p) if p.path.is_ident("self"))
}

/// Parameter names in order; `None` when a parameter is not a plain name.
fn parameter_names(sig: &syn::Signature) -> Option<Vec<String>> {
    sig.inputs
        .iter()
        .filter_map(|a| match a {
            syn::FnArg::Typed(t) => Some(t),
            syn::FnArg::Receiver(_) => None,
        })
        .map(|t| match &*t.pat {
            Pat::Ident(i) if i.ident != "_" && i.subpat.is_none() => Some(i.ident.to_string()),
            _ => None,
        })
        .collect()
}

fn same_names<'e>(names: &[String], args: impl Iterator<Item = &'e Expr>, skip: usize) -> bool {
    let args: Vec<&Expr> = args.skip(skip).collect();
    args.len() == names.len()
        && args
            .iter()
            .zip(names)
            .all(|(a, n)| matches!(a, Expr::Path(p) if p.path.is_ident(n)))
}

/// The kind of a use of a declaration that is neither a call nor an assignment:
/// a type is used as a type, anything else is read.
pub(super) fn plain(kind: SymbolKind) -> ReferenceKind {
    if matches!(kind, SymbolKind::Type | SymbolKind::Interface) {
        ReferenceKind::Type
    } else {
        ReferenceKind::Read
    }
}

impl Walker<'_> {
    /// `left = right` or `left += right`: a path or field on the left is
    /// written, whatever the left holds inside is read as usual.
    pub(super) fn assignment(&mut self, left: &Expr, right: &Expr) {
        let target = peel(left);
        self.assigned = matches!(target, Expr::Path(_) | Expr::Field(_));
        self.visit_expr(target);
        self.assigned = false;
        self.visit_expr(right);
    }
}
