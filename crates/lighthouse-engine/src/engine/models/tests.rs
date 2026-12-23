use super::*;

use lighthouse_plugin::{
    Capabilities, CreateFineTuningJobRequest, Error, FineTuningJob, Plugin, PluginManifest,
    Registry, Supports, SystemOneRequest, SystemOneResponse,
};
use lighthouse_spec::Config;

struct Echo(Model);

impl ModelClient for Echo {
    fn manifest(&self) -> &Model {
        &self.0
    }

    fn classify(&self, _: &SystemOneRequest) -> Result<SystemOneResponse, Error> {
        Ok(SystemOneResponse {
            model: "echo".to_owned(),
            answers: BTreeMap::new(),
            usage: serde_json::Value::Null,
        })
    }

    fn train(&self, _: &CreateFineTuningJobRequest) -> Result<FineTuningJob, Error> {
        Err(Error::Failed("no".to_owned()))
    }
}

struct Models {
    manifest: PluginManifest,
    model: Model,
}

impl Plugin for Models {
    fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    fn models(&self) -> Vec<Box<dyn ModelClient>> {
        vec![Box::new(Echo(self.model.clone()))]
    }
}

#[test]
fn run_resolves_only_models_that_declare_classification() {
    for supported in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let mut registry = Registry::default();
        registry
            .register(&Models {
                manifest: PluginManifest {
                    id: "echo".to_owned(),
                    version: "1".to_owned(),
                },
                model: Model {
                    id: "echo".to_owned(),
                    object: "model".to_owned(),
                    created: 0,
                    owned_by: "echo".to_owned(),
                    capabilities: Capabilities {
                        classification: Some(Supports { supported }),
                        ..Capabilities::default()
                    },
                    version: "1".to_owned(),
                    deterministic: true,
                    abstains: false,
                    cost: 0.0,
                },
            })
            .unwrap();
        let config = Config::parse_inline(
            "plugins = [\"echo\"]\n[models.providers.work]\nplugin = \"echo\"\n",
        )
        .unwrap();
        let engine = super::super::Engine::new(
            registry,
            config,
            lighthouse_test_support::bundled(),
            dir.path(),
        )
        .unwrap()
        .with_models(super::super::ModelOptions::default());
        let scopes = Scopes::default();
        let models = RunModels::new(&engine, &scopes, Ok(None), Arc::default());

        assert_eq!(models.pool.model("work/echo").is_some(), supported);
        if !supported {
            let notes = models.pool.finish();
            assert!(
                notes
                    .iter()
                    .any(|note| note.contains("does not list `classification`")),
                "{notes:?}"
            );
        }
    }
}

/// The route a rule judges by is the one the host says is met: a run
/// has a layer for a rule exactly when `Model(Classification)` is satisfied.
#[test]
fn layers_is_empty_exactly_when_the_host_cannot_route_classification() {
    use crate::Place;
    use lighthouse_model::ucm::{Requirement, Requirements};

    let routes = [None, Some("work/missing"), Some("work/echo")];
    let projects = [None, Some("work/missing"), Some("work/echo")];
    for rule_route in routes {
        for project in projects {
            let dir = tempfile::tempdir().unwrap();
            let mut registry = lighthouse_test_support::registry();
            registry
                .register(&Models {
                    manifest: PluginManifest {
                        id: "echo".to_owned(),
                        version: "1".to_owned(),
                    },
                    model: Model {
                        id: "echo".to_owned(),
                        object: "model".to_owned(),
                        created: 0,
                        owned_by: "echo".to_owned(),
                        capabilities: Capabilities {
                            classification: Some(Supports { supported: true }),
                            ..Capabilities::default()
                        },
                        version: "1".to_owned(),
                        deterministic: true,
                        abstains: false,
                        cost: 0.0,
                    },
                })
                .unwrap();
            let mut text = String::from("plugins = [\"echo\", \"design\"]\n[models]\n");
            if let Some(project) = project {
                text.push_str(&format!("classification = \"{project}\"\n"));
            }
            text.push_str("[models.providers.work]\nplugin = \"echo\"\n");
            text.push_str("[rules.\"design/task-shutdown\"]\nlevel = \"warn\"\n");
            if let Some(route) = rule_route {
                text.push_str(&format!("classification = \"{route}\"\n"));
            }
            let engine = super::super::Engine::new(
                registry,
                Config::parse_inline(&text).unwrap(),
                lighthouse_test_support::bundled(),
                dir.path(),
            )
            .unwrap()
            .with_models(super::super::ModelOptions::default());
            let scopes = Scopes::default();
            let models = RunModels::new(&engine, &scopes, Ok(None), Arc::default());
            let needs = Requirements::default()
                .with(Requirement::Model(lighthouse_model::Task::Classification));
            let place = Place {
                rule: "design/task-shutdown",
                language: None,
            };

            let routed = engine.host().satisfies(&place, &needs).is_ok();

            assert_eq!(
                !models.layers("design/task-shutdown").is_empty(),
                routed,
                "rule route {rule_route:?}, project {project:?}"
            );
        }
    }
}
