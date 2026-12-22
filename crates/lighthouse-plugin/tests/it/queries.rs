//! What the attributes of rules are made of: the fields the rules read, merged by
//! the sort of subject, and the plugin that supplies the queries.

use std::{collections::BTreeSet, sync::Arc};

use lighthouse_graph::Graph;
use lighthouse_model::{Diagnostic, Options, RunScope, Severity, ucm::Applicability};
use lighthouse_plugin::{
    Context, Error, Level, NoQueries, Plugin, PluginManifest, Pulling, Queries, Reads, Registry,
    Rule, RuleManifest, Workspace,
};

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

struct Reading {
    manifest: RuleManifest,
    reads: Option<(&'static str, Reads)>,
}

impl Reading {
    fn of(subject: Option<&'static str>, fields: &[&str]) -> Self {
        Self {
            manifest: RuleManifest {
                id: "t/r".to_owned(),
                uid: None,
                severity: Severity::Warn,
                scope: RunScope::File,
                description: String::new(),
                docs: String::new(),
                analyzers: Vec::new(),
                capabilities: Vec::new(),
                applicability: Applicability::default(),
                revision: None,
                tools: Vec::new(),
            },
            reads: subject.map(|subject| {
                (
                    subject,
                    Reads {
                        fields: set(fields),
                        ..Reads::default()
                    },
                )
            }),
        }
    }
}

impl Rule for Reading {
    fn manifest(&self) -> &RuleManifest {
        &self.manifest
    }
    fn validate(&self, _: &Options) -> Result<(), Error> {
        Ok(())
    }
    fn check(&self, _: &Context, _: &Options) -> Result<Vec<Diagnostic>, Error> {
        Ok(Vec::new())
    }
    fn reads(&self) -> Option<(&'static str, Reads)> {
        self.reads.clone()
    }
}

struct Pulled(PluginManifest, Arc<dyn Pulling>);

impl Plugin for Pulled {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn pulling(&self) -> Option<Arc<dyn Pulling>> {
        Some(self.1.clone())
    }
}

struct Nothing;

impl Pulling for Nothing {
    fn attribute_params(
        &self,
        _: &mut lighthouse_graph::Graph,
        _: &str,
        _: &std::path::Path,
        _: lighthouse_model::Options,
    ) -> Result<(), lighthouse_graph::Error> {
        Ok(())
    }

    fn inputs(
        &self,
        _: &mut Graph,
        _: &[&dyn Rule],
        _: &Workspace,
    ) -> Result<(), lighthouse_graph::Error> {
        Ok(())
    }
    fn release(
        &self,
        _: &Graph,
        _: (&str, &Reads),
        _: &str,
    ) -> Result<(), lighthouse_graph::Error> {
        Ok(())
    }
    fn queries<'g>(&self, _: &'g Graph) -> Box<dyn Queries + 'g> {
        Box::new(NoQueries)
    }
}

#[test]
fn reads_merge() {
    let mut reads = Reads {
        fields: set(&["name"]),
        ..Reads::default()
    };

    reads.merge(&Reads {
        fields: set(&["doc"]),
        dynamic: true,
        related: vec![Level {
            fields: set(&["callers"]),
            ..Level::default()
        }],
    });
    reads.merge(&Reads::default());

    assert_eq!(reads.fields, set(&["doc", "name"]));
    assert_eq!(reads.related[0].fields, set(&["callers"]));
    assert!(reads.dynamic);
    assert!(!reads.related[0].dynamic);
}

#[test]
fn reads_of() {
    let rules = [
        Reading::of(Some("symbol"), &["name"]),
        Reading::of(Some("symbol"), &["doc"]),
        Reading::of(Some("test"), &["name"]),
        Reading::of(None, &[]),
    ];

    let found = lighthouse_plugin::reads_of(rules.iter().map(|rule| rule as &dyn Rule));

    assert_eq!(found.len(), 2);
    assert_eq!(found["symbol"].fields, set(&["doc", "name"]));
    assert_eq!(found["test"].fields, set(&["name"]));
}

fn named(id: &str, pulling: &Arc<dyn Pulling>) -> Pulled {
    Pulled(
        PluginManifest {
            id: id.to_owned(),
            version: "0".to_owned(),
        },
        pulling.clone(),
    )
}

#[test]
fn registry_pulling() {
    let mut registry = Registry::default();
    assert!(registry.pulling().is_none());
    let pulling: Arc<dyn Pulling> = Arc::new(Nothing);

    registry.register(&named("t", &pulling)).unwrap();

    assert!(registry.pulling().is_some());
}

#[test]
fn registry_register_takes_plugins_that_pull_the_attributes_the_same_way_and_refuses_another() {
    let (one, other): (Arc<dyn Pulling>, Arc<dyn Pulling>) = (Arc::new(Nothing), Arc::new(Nothing));
    let mut registry = Registry::default();
    registry.register(&named("first", &one)).unwrap();

    let same = registry.register(&named("second", &one));
    let another = registry.register(&named("third", &other));

    assert!(same.is_ok());
    assert!(matches!(another, Err(lighthouse_plugin::Error::Pulling(id)) if id == "third"));
    assert!(!registry.has_plugin("third"), "nothing of it is kept");
}

#[test]
fn registry_replace_pulling() {
    let (one, other): (Arc<dyn Pulling>, Arc<dyn Pulling>) = (Arc::new(Nothing), Arc::new(Nothing));
    let mut registry = Registry::default();
    registry.register(&named("first", &one)).unwrap();

    registry.replace_pulling(other.clone());

    assert!(registry.register(&named("second", &other)).is_ok());
    assert!(registry.register(&named("third", &one)).is_err());
}

#[test]
fn analyzer_context_analysis() {
    let mut analyses = lighthouse_plugin::Analyses::new();
    analyses.insert("a/count", String::new(), serde_json::json!(3));
    let model = lighthouse_model::ucm::Project::default();
    let ctx = lighthouse_plugin::AnalyzerContext {
        model: &model,
        file: None,
        analyses: &analyses,
    };

    assert_eq!(ctx.analysis::<u32>("a/count").unwrap(), 3);
    assert!(matches!(
        ctx.analysis::<u32>("a/missing"),
        Err(Error::MissingAnalysis(_))
    ));
}

#[test]
fn a_level_merges_what_is_read_of_the_nodes_at_a_hop() {
    let mut level = Level {
        fields: set(&["name"]),
        ..Level::default()
    };

    level.merge(&Level {
        fields: set(&["doc"]),
        dynamic: true,
        attributes: set(&["weight"]),
    });

    assert_eq!(level.fields, set(&["doc", "name"]));
    assert!(level.dynamic);
    assert_eq!(level.attributes, set(&["weight"]));
}
