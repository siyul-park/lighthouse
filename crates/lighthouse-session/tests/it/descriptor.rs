//! How the check and the fix of a rule run on this machine, for this
//! project.

use lighthouse_report::{Aim, CheckBy, FixBy};
use lighthouse_session::Fixing;
use lighthouse_spec::Server;

use crate::fixture::{UNSANDBOXED, project, project_with, session};

#[test]
fn fixing() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    // The fix of a command rule runs without any trust step.
    let rule = session.catalog.rule("local/short").unwrap();
    let fix = fixing
        .describe(rule, Aim::Rule("local/short"))
        .unwrap()
        .fix
        .unwrap();
    assert!(fix.runs && fix.why.is_none());
}

#[test]
fn fixing_all() {
    let dir = project("error");
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    let all = fixing.all(
        &session.catalog,
        ["local/short", "core/max-lines", "local/none"],
    );
    // A rule that is not in the catalog has no descriptor.
    assert!(all.keys().eq(["core/max-lines", "local/short"]));
    let short = &all["local/short"];
    assert_eq!(short.check.by, CheckBy::Cel);
    assert_eq!(short.fix.as_ref().unwrap().by, FixBy::Command);
}

#[test]
fn fixing_describe() {
    let dir = project_with("error", UNSANDBOXED);
    let session = session(dir.path());
    let fixing = Fixing::of(&session).unwrap();
    let rule = session.catalog.rule("local/short").unwrap();

    let whole = fixing.describe(rule, Aim::Rule("local/short")).unwrap();
    assert_eq!(whole.check.by, CheckBy::Cel);
    assert!(whole.check.runs);
    let fix = whole.fix.unwrap();
    assert!(fix.runs && fix.why.is_none());
    assert!(!whole.brief, "a safe fix that runs needs no brief");

    // The application is aimed at what was asked for.
    let one = fixing
        .describe(rule, Aim::Findings(&["abcdef0123"]))
        .unwrap();
    assert_ne!(one.fix.unwrap().apply, fix.apply);

    // An `unsafe` fix asks for a brief.
    let warned = crate::fixture::session(project_with("warn", UNSANDBOXED).path());
    let fixing = Fixing::of(&warned).unwrap();
    let rule = warned.catalog.rule("local/short").unwrap();
    assert!(
        fixing
            .describe(rule, Aim::Rule("local/short"))
            .unwrap()
            .brief
    );
}

const WITH_MODEL_BLOCK: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/judged
spec:
  title: Judged
  context: One language is judged by a model.
  scope: { subject: file }
  requirement: A note MUST NOT say hello.
  severity: warn
  check:
    type: cel
    select: file
    where: 'object.path.endsWith(".txt")'
    message: m
  languages:
    text:
      check:
        type: model
        prompt: Does it say hello?
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: hello }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: bye }]
"#;

#[test]
fn a_rule_with_a_model_block_does_not_run_where_no_classifier_is_bound() {
    let dir = project_with("error", UNSANDBOXED);
    crate::fixture::write(
        dir.path(),
        ".lighthouse/rules/judged.yaml",
        WITH_MODEL_BLOCK,
    );
    let session = session(dir.path());
    let rule = session.catalog.rule("local/judged").unwrap();

    let described = Fixing::of(&session)
        .unwrap()
        .describe(rule, Aim::Rule("local/judged"))
        .unwrap();

    assert_eq!(described.check.by, CheckBy::Cel);
    assert!(!described.check.runs);
}

/// How the project binds models: the classifier of the project, the route of
/// every rule that asks a model, and the agent, each or none.
struct Binding {
    name: &'static str,
    classification: bool,
    /// What the rules route to: a model that serves, one that does not exist.
    route: Option<bool>,
    agent: bool,
}

const BINDINGS: [Binding; 8] = [
    Binding {
        name: "none",
        classification: false,
        route: None,
        agent: false,
    },
    Binding {
        name: "classification",
        classification: true,
        route: None,
        agent: false,
    },
    Binding {
        name: "route only",
        classification: false,
        route: Some(true),
        agent: false,
    },
    Binding {
        name: "route and classification",
        classification: true,
        route: Some(true),
        agent: false,
    },
    Binding {
        name: "unusable route",
        classification: false,
        route: Some(false),
        agent: false,
    },
    Binding {
        name: "unusable route and classification",
        classification: true,
        route: Some(false),
        agent: false,
    },
    Binding {
        name: "agent",
        classification: false,
        route: None,
        agent: true,
    },
    Binding {
        name: "everything",
        classification: true,
        route: Some(true),
        agent: true,
    },
];

fn spec_of(binding: &Binding, sandboxed: bool, routed: &[&str]) -> String {
    let mut spec =
        format!("[sandbox]\nenabled = {sandboxed}\n[fix]\nrules = [\"design/exported-doc\"]\n");
    spec.push_str("[models]\n");
    if binding.classification {
        spec.push_str("classification = \"cls/m\"\n");
    }
    if binding.agent {
        spec.push_str("agent = \"agt/m\"\n");
    }
    spec.push_str(
        "[models.providers.cls]\ncommand = [\"sh\", \"c.sh\"]\nprotocol = \"typesafe\"\n",
    );
    spec.push_str("[models.providers.agt]\ncommand = [\"sh\", \"a.sh\"]\n");
    if let Some(serves) = binding.route {
        let model = if serves { "cls/m" } else { "nowhere/m" };
        for rule in routed {
            spec.push_str(&format!(
                "[rules.\"{rule}\"]\nlevel = \"warn\"\nclassification = \"{model}\"\n"
            ));
        }
    }
    spec
}

/// Whether the descriptor of every rule says what the project and the machine
/// allow, computed here from the bindings and the sandbox alone, never through
/// `Environment::satisfies`.
#[test]
fn the_descriptor_says_what_the_project_and_the_machine_allow() {
    let routed: Vec<&str> = lighthouse_test_support::bundled()
        .rules()
        .filter(|rule| rule.asks_model())
        .map(|rule| rule.id())
        .chain(["local/judged"])
        .collect();
    let sandbox_works = lighthouse_process::sandbox_available().is_ok();
    let mut judged = 0;
    for binding in &BINDINGS {
        for sandboxed in [false, true] {
            let sandbox_ok = !sandboxed || sandbox_works;
            let dir = project_with("error", &spec_of(binding, sandboxed, &routed));
            crate::fixture::write(
                dir.path(),
                ".lighthouse/rules/judged.yaml",
                WITH_MODEL_BLOCK,
            );
            let session = session(dir.path());
            let fixing = Fixing::of(&session).unwrap();
            for rule in session.catalog.rules() {
                let Some(described) = fixing.describe(rule, Aim::Rule(rule.id())) else {
                    continue;
                };
                let context = format!("{} with {} (sandbox {sandboxed})", rule.id(), binding.name);
                let serves = binding.classification || binding.route == Some(true);
                let program = rule
                    .checks()
                    .any(|check| check.kind.block().program().is_some());
                let asks = rule.asks_model();
                let runs = (!asks || (serves && sandbox_ok)) && (!program || sandbox_ok);
                assert_eq!(described.check.runs, runs, "check of {context}");
                judged += usize::from(asks);

                if let Some(fix) = described.fix {
                    let fixed_by_model = rule.fixes().next().is_none();
                    let runs = if fixed_by_model {
                        binding.agent && sandbox_ok
                    } else {
                        match rule.primary_fix().unwrap().kind.block().served_by() {
                            Server::Fixer => true,
                            Server::Program => sandbox_ok,
                            Server::Agent => binding.agent && sandbox_ok,
                            Server::None => false,
                        }
                    };
                    assert_eq!(fix.runs, runs, "fix of {context}");
                }
            }
        }
    }
    assert!(
        judged > 100,
        "rules that ask a model were described: {judged}"
    );
}
