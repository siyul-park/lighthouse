//! The `role` attribute of a function and the constructor attributes beside it.

use lighthouse_model::ucm::{Symbol, SymbolKind};
use serde_json::{Map, Value, json};

use super::{Builder, Summary};
use crate::layout;
use crate::library::Needs;

/// What a function is, as the providers and the project's conventions say.
#[derive(Clone, Copy, Default)]
pub(super) struct Flags {
    pub test: bool,
    pub implementation: bool,
    pub constructor: bool,
    pub entrypoint: bool,
    pub method: bool,
}

impl Builder<'_> {
    /// `constructor_named`, `configures`, `role` and `built`, for the expressions that
    /// mention them.
    pub(super) fn role_fields(
        &self,
        map: &mut Map<String, Value>,
        symbol: &Symbol,
        summary: Summary<'_>,
        needs: &Needs,
    ) {
        if needs.field("constructor_named") {
            map.insert(
                "constructor_named".to_owned(),
                json!(self.constructor_named(symbol)),
            );
        }
        if needs.field("param_structs") {
            map.insert(
                "param_structs".to_owned(),
                self.param_structs(symbol, summary),
            );
        }
        if needs.field("configures") {
            let named = summary
                .get()
                .and_then(|s| s.configures.as_deref())
                .and_then(|id| id.rsplit_once("::"))
                .map_or("", |(_, name)| name);
            map.insert("configures".to_owned(), json!(named));
        }
        if needs.field("role") {
            map.insert("role".to_owned(), json!(self.role(symbol, summary)));
        }
        if needs.field("built") {
            map.insert("built".to_owned(), json!(self.built(symbol, summary)));
        }
    }

    /// Whether the name is one of the language's constructor prefixes, or one
    /// followed by a new word.
    pub(super) fn constructor_named(&self, symbol: &Symbol) -> bool {
        let language = self.language_of(symbol);
        self.ws
            .constructor_prefixes(language)
            .iter()
            .any(|p| layout::has_word_prefix(&symbol.name, p))
    }

    /// What a constructor builds: the type it returns when it constructs
    /// (Go `func New() *Program`, whose name says nothing); else the type of its module that the name without
    /// its prefix names, as written (`NewServer` builds `Server`) or with a
    /// lowercase first letter (`newServer` builds `server`); else that name
    /// itself; else its owner (`Server::new`); else its own name.
    pub(super) fn built(&self, symbol: &Symbol, summary: Summary<'_>) -> String {
        let returned = summary
            .get()
            .filter(|s| s.constructs)
            .and_then(|s| s.signature.results.iter().find_map(|r| r.symbol.as_deref()))
            .and_then(|id| id.rsplit_once("::"))
            .map(|(_, name)| name);
        if let Some(name) = returned {
            return name.to_owned();
        }
        let named = self
            .ws
            .constructor_prefixes(self.language_of(symbol))
            .iter()
            .filter(|p| layout::has_word_prefix(&symbol.name, p))
            .filter_map(|p| symbol.name.strip_prefix(p.as_str()))
            .find(|rest| !rest.is_empty());
        if let Some(rest) = named {
            let mut chars = rest.chars();
            let lowered: String = chars
                .next()
                .into_iter()
                .flat_map(char::to_lowercase)
                .chain(chars)
                .collect();
            let declared = |name: &str| {
                self.project.symbols().any(|s| {
                    matches!(s.kind, SymbolKind::Type | SymbolKind::Interface)
                        && s.name == name
                        && s.id.module() == symbol.id.module()
                })
            };
            if declared(rest) {
                return rest.to_owned();
            }
            if declared(&lowered) {
                return lowered;
            }
        }
        let owner = symbol
            .owner
            .as_ref()
            .and_then(|o| self.project.symbol(o))
            .map(|o| o.name.as_str());
        named.or(owner).unwrap_or(&symbol.name).to_owned()
    }

    pub(super) fn language_of(&self, symbol: &Symbol) -> &str {
        self.project
            .language_of(symbol)
            .unwrap_or(self.language.as_str())
    }

    /// What a function is for: the first role its flags give (see
    /// [`precedence`]). Empty for anything that is not a function.
    pub(super) fn role(&self, symbol: &Symbol, summary: Summary<'_>) -> &'static str {
        if !matches!(
            symbol.kind,
            SymbolKind::Function | SymbolKind::Method | SymbolKind::Test
        ) {
            return "";
        }
        precedence(Flags {
            test: symbol.kind == SymbolKind::Test || self.project.in_test(&symbol.id),
            implementation: symbol.implementation,
            constructor: summary.get().is_some_and(|s| s.constructs)
                || self.constructor_named(symbol),
            entrypoint: self.entrypoint(symbol),
            method: symbol.kind == SymbolKind::Method,
        })
    }

    /// Go `main` and `init` in `package main` (`init` in any package), Rust
    /// `main` at the root of a binary target.
    pub(super) fn entrypoint(&self, symbol: &Symbol) -> bool {
        if symbol.owner.is_some() {
            return false;
        }
        let module = symbol.id.module();
        match (self.language_of(symbol), symbol.name.as_str()) {
            ("go", "init") => true,
            ("go", "main") => self
                .project
                .module(module)
                .is_some_and(|m| m.name.as_deref() == Some("main")),
            ("rust", "main") => module.contains("[bin:") && !module.contains('/'),
            _ => false,
        }
    }
}

/// The role of a function: `test`, `implementation` (an interface or trait
/// fixes its signature), `constructor`, `entrypoint`, then `method` or
/// `function`; the first flag set wins.
pub(super) fn precedence(flags: Flags) -> &'static str {
    let ordered = [
        (flags.test, "test"),
        (flags.implementation, "implementation"),
        (flags.constructor, "constructor"),
        (flags.entrypoint, "entrypoint"),
    ];
    ordered
        .into_iter()
        .find_map(|(set, role)| set.then_some(role))
        .unwrap_or(if flags.method { "method" } else { "function" })
}
