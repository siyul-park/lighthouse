//! What the attributes of rules are made of: the fields the rules read, merged by
//! the kind of subject, and the plugin that supplies the queries.

use std::{collections::BTreeSet, sync::Arc};

use lighthouse_graph::Graph;
use lighthouse_plugin::{
    AttributeSource, Checker, Level, NoQueries, Plugin, PluginManifest, Queries, Reads, Registry,
    Workspace,
};

fn set(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}

struct Pulled(PluginManifest, Arc<dyn AttributeSource>);

impl Plugin for Pulled {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }
    fn attribute_source(&self) -> Option<Arc<dyn AttributeSource>> {
        Some(self.1.clone())
    }
}

struct Nothing;

impl AttributeSource for Nothing {
    fn attribute_params(
        &self,
        _: &mut lighthouse_graph::Graph,
        _: &[&std::path::Path],
        _: std::collections::BTreeMap<String, lighthouse_model::Params>,
    ) -> Result<(), lighthouse_graph::Error> {
        Ok(())
    }

    fn inputs(
        &self,
        _: &mut Graph,
        _: &[&dyn Checker],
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

    fn measures(
        &self,
        _: &Graph,
        _: &str,
        _: &lighthouse_model::ucm::SymbolId,
    ) -> Result<serde_json::Map<String, serde_json::Value>, lighthouse_graph::Error> {
        Ok(Default::default())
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

fn named(id: &str, attribute_source: &Arc<dyn AttributeSource>) -> Pulled {
    Pulled(
        PluginManifest {
            id: id.to_owned(),
            version: "0".to_owned(),
        },
        attribute_source.clone(),
    )
}

#[test]
fn registry_attribute_source() {
    let mut registry = Registry::default();
    assert!(registry.attribute_source().is_none());
    let attribute_source: Arc<dyn AttributeSource> = Arc::new(Nothing);

    registry.register(&named("t", &attribute_source)).unwrap();

    assert!(registry.attribute_source().is_some());
}

#[test]
fn registry_register_takes_plugins_that_pull_the_attributes_the_same_way_and_refuses_another() {
    let (one, other): (Arc<dyn AttributeSource>, Arc<dyn AttributeSource>) =
        (Arc::new(Nothing), Arc::new(Nothing));
    let mut registry = Registry::default();
    registry.register(&named("first", &one)).unwrap();

    let same = registry.register(&named("second", &one));
    let another = registry.register(&named("third", &other));

    assert!(same.is_ok());
    assert!(matches!(another, Err(lighthouse_plugin::Error::AttributeSource(id)) if id == "third"));
    assert!(!registry.has_plugin("third"), "nothing of it is kept");
}

#[test]
fn registry_replace_attribute_source() {
    let (one, other): (Arc<dyn AttributeSource>, Arc<dyn AttributeSource>) =
        (Arc::new(Nothing), Arc::new(Nothing));
    let mut registry = Registry::default();
    registry.register(&named("first", &one)).unwrap();

    registry.replace_attribute_source(other.clone());

    assert!(registry.register(&named("second", &other)).is_ok());
    assert!(registry.register(&named("third", &one)).is_err());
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
