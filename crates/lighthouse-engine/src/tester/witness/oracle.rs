//! The oracle: one engine run over the scratch project of a cell and a
//! language, the findings read per package as the arrangements each rule
//! flags, and the verdict composed from them. The flags of a rule are
//! kept in the graph under everything they depend on, so an unchanged
//! rule is never run again.

use std::{collections::BTreeSet, sync::Arc};

use lighthouse_graph::{Durability, Graph};
use lighthouse_logic::Assumption;
use lighthouse_plugin::Registry;
use lighthouse_spec::{Attribute, AttributeParams, Catalog, Rule};
use serde_json::{Map, Value};

use super::{
    Alphabet, CellKey, FLAGS, Flags, FlagsKey, Incomplete, Language, Provenance, Scratch, Setting,
    VERDICT, Verdict, enumerate, run,
};

/// Runs the rules of a cell over the shapes that can break their order.
pub struct Oracle<'a> {
    registry: Box<dyn Fn() -> Arc<Registry> + Send + Sync + 'a>,
    catalog: &'a Catalog,
}

/// The rules that are in force together for one language, each with the
/// options it is configured with: one effective configuration.
pub struct Cell<'a> {
    pub language: &'a str,
    pub rules: Vec<(&'a Rule, Map<String, Value>)>,
    /// What the project configures of the params of the attributes the
    /// rules read, by attribute id: the same configuration they run with.
    pub attributes: AttributeParams,
}

/// A verdict, and which rules had to be run to give it: none when every
/// flags were kept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Searched {
    pub verdict: Verdict,
    pub ran: Vec<String>,
}

/// A rule of the cell as the search keys it.
struct Member<'d> {
    assumption: Assumption,
    rule: &'d Rule,
    options: &'d Map<String, Value>,
}

impl<'a> Oracle<'a> {
    /// An oracle over `catalog` that builds a fresh registry from `registry`
    /// for every run.
    pub fn new(registry: impl Fn() -> Registry + Send + Sync + 'a, catalog: &'a Catalog) -> Self {
        Self {
            registry: Box::new(move || Arc::new(registry())),
            catalog,
        }
    }

    /// An oracle that runs every search over `registry`, the one a project's
    /// own engine runs with, shared between the runs.
    pub fn sharing(registry: Arc<Registry>, catalog: &'a Catalog) -> Self {
        Self {
            registry: Box::new(move || Arc::clone(&registry)),
            catalog,
        }
    }

    /// The contradictions among the shapes of up to `bound` declarations of
    /// `cell`. Whatever keeps the search from being done (no renderer, an
    /// alphabet that lacks a group, a plugin that crashed or could not read a
    /// file) is an incomplete verdict that says why, never a verdict.
    pub fn search(&self, graph: &mut Graph, cell: &Cell<'_>, bound: usize) -> Searched {
        self.searched(graph, cell, bound)
            .unwrap_or_else(|reason| Searched {
                verdict: Verdict::incomplete(vec![reason]),
                ran: Vec::new(),
            })
    }

    fn searched(
        &self,
        graph: &mut Graph,
        cell: &Cell<'_>,
        bound: usize,
    ) -> Result<Searched, Incomplete> {
        let language = Language::of(cell.language)?;
        let pairs: Vec<(&Rule, &Map<String, Value>)> =
            cell.rules.iter().map(|(d, o)| (*d, o)).collect();
        let defaults = Map::new();
        let read: BTreeSet<&str> = pairs
            .iter()
            .flat_map(|(rule, _)| {
                rule.attribute_use()
                    .in_block(language.id())
                    .closure_in(language.id())
            })
            .map(String::as_str)
            .collect();
        let attributes: Vec<(&Attribute, &Map<String, Value>)> = read
            .into_iter()
            .filter_map(|id| self.catalog.attribute(id))
            .map(|attribute| {
                (
                    attribute,
                    cell.attributes.get(attribute.id()).unwrap_or(&defaults),
                )
            })
            .collect();
        let params = resolved(language, &attributes)?;
        let alphabet = Alphabet::of(language, &pairs, &params)?;
        let registry = (self.registry)();
        let shapes = enumerate(language, alphabet, bound)?;
        let provenance = Provenance {
            renderer: Scratch::digest(language, alphabet, &shapes),
            provider: run::provider(&registry),
            tool: crate::cache::build_identity(),
            injected: run::injected(self.catalog, language).map_err(Incomplete::Failed)?,
        };
        let setting = Setting::new(language, alphabet, bound, provenance);
        let members = members(language, &pairs, &params).map_err(Incomplete::Failed)?;
        let missing = missing(graph, &setting, &members).map_err(Incomplete::Failed)?;
        let ran: Vec<String> = missing.iter().map(|m| m.assumption.uid.clone()).collect();
        if !missing.is_empty() {
            let rules: Vec<(&Rule, &Map<String, Value>)> =
                missing.iter().map(|m| (m.rule, m.options)).collect();
            let configured: AttributeParams = attributes
                .iter()
                .map(|(attribute, params)| (attribute.id().to_owned(), (*params).clone()))
                .collect();
            let flags = run::flags(
                self.catalog,
                registry,
                language,
                alphabet,
                bound,
                &rules,
                &configured,
            )
            .map_err(Incomplete::Failed)?;
            for member in &missing {
                let key = key(&setting, member);
                let found = flags.get(member.rule.id()).cloned().unwrap_or_default();
                graph
                    .set_input(&FLAGS, &key, Flags(found), Durability::Stable)
                    .map_err(failed)?;
            }
        }
        let cell = CellKey {
            setting,
            rules: members.iter().map(|m| m.assumption.clone()).collect(),
        };
        let verdict = graph.query(&VERDICT, &cell).map_err(failed)?;
        graph.commit().map_err(failed)?;
        Ok(Searched {
            verdict: (*verdict).clone(),
            ran,
        })
    }
}

/// A reason the search could not run.
fn failed(why: impl std::fmt::Display) -> Incomplete {
    Incomplete::Failed(why.to_string())
}

/// The members of the cell, sorted by assumption.
fn members<'d>(
    language: Language,
    pairs: &[(&'d Rule, &'d Map<String, Value>)],
    attributes: &AttributeParams,
) -> Result<Vec<Member<'d>>, String> {
    let mut members = Vec::new();
    for &(rule, options) in pairs {
        let read: AttributeParams = rule
            .attribute_use()
            .in_block(language.id())
            .closure_in(language.id())
            .iter()
            .filter_map(|id| Some((id.clone(), attributes.get(id)?.clone())))
            .collect();
        let assumption = Assumption::of(rule, options, Some(language.id()), &read)
            .map_err(|why| why.to_string())?;
        members.push(Member {
            assumption,
            rule,
            options,
        });
    }
    members.sort_by(|a, b| a.assumption.cmp(&b.assumption));
    Ok(members)
}

/// The params each attribute runs with for `language`, defaults applied.
fn resolved(
    language: Language,
    attributes: &[(&Attribute, &Map<String, Value>)],
) -> Result<AttributeParams, Incomplete> {
    attributes
        .iter()
        .map(|(attribute, configured)| {
            let params = attribute
                .resolve_params(configured, Some(language.id()))
                .map_err(|error| Incomplete::Options {
                    rule: attribute.id().to_owned(),
                    reason: error.to_string(),
                })?;
            Ok((attribute.id().to_owned(), params))
        })
        .collect()
}

/// The members whose flags the graph does not hold.
fn missing<'m, 'd>(
    graph: &Graph,
    setting: &Setting,
    members: &'m [Member<'d>],
) -> Result<Vec<&'m Member<'d>>, String> {
    let mut missing = Vec::new();
    for member in members {
        let known = graph
            .input(&FLAGS, &key(setting, member))
            .map_err(|why| why.to_string())?;
        if known.is_none() {
            missing.push(member);
        }
    }
    Ok(missing)
}

fn key(setting: &Setting, member: &Member<'_>) -> FlagsKey {
    FlagsKey {
        assumption: member.assumption.clone(),
        setting: setting.clone(),
    }
}
