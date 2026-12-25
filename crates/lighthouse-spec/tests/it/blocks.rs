//! What each kind of block says it needs, and the questions a rule answers
//! from them.

use lighthouse_model::{
    Safety, Task,
    ucm::{Capability, Requirement, Requirements},
};
use lighthouse_spec::{
    BLOCK_TYPES, CelCheck, CelFix, Check, CheckKind, CommandCheck, CommandFix, Fix, FixKind,
    FixScope, ModelCheck, ModelFix, Program, Rule,
};
use serde_json::{Value, json};

fn cel() -> lighthouse_spec::Env {
    lighthouse_test_support::cel()
}

fn program(argv0: &str) -> Program {
    Program::of(vec![argv0.to_owned(), "--check".to_owned()])
}

fn fix(kind: FixKind) -> Fix {
    Fix {
        safety: Safety::Unsafe,
        requires: vec![Capability::Overlays],
        priority: 0,
        kind,
    }
}

fn check(kind: CheckKind) -> Check {
    Check {
        requires: vec![Capability::Overlays],
        kind,
    }
}

fn cel_fix(edits: &str) -> FixKind {
    FixKind::Cel(CelFix {
        edits: edits.to_owned(),
        scope: None,
    })
}

#[test]
fn a_cel_check_needs_only_the_capabilities_it_declares() {
    let kind = CheckKind::Cel(CelCheck {
        select: None,
        variables: Vec::new(),
        condition: "true".to_owned(),
        message: "m".to_owned(),
        evidence: Default::default(),
        at: None,
        identity: None,
        abstain: None,
        prompt: None,
    });

    let needs = check(kind).requirements(Some(&cel()));

    assert_eq!(
        needs,
        Requirements::default().with(Requirement::Capability(Capability::Overlays))
    );
}

#[test]
fn a_command_check_needs_its_program_and_the_capabilities_it_declares() {
    let kind = CheckKind::Command(CommandCheck {
        program: program("gofmt"),
        files: Vec::new(),
    });

    let needs = check(kind).requirements(None);

    assert_eq!(needs.program(), Some("gofmt"));
    assert_eq!(
        needs.capabilities().collect::<Vec<_>>(),
        [Capability::Overlays]
    );
}

#[test]
fn a_model_check_needs_a_classifier() {
    let needs = check(CheckKind::Model(ModelCheck::default())).requirements(None);

    assert!(needs.contains(&Requirement::Model(Task::Classification)));
}

#[test]
fn a_cel_fix_needs_what_its_edits_imply_when_they_are_read() {
    let kind = cel_fix("[rename(request.finding.symbol, 'x')]");

    let read = fix(kind.clone()).requirements(Some(&cel()));
    let unread = fix(kind).requirements(None);

    assert_eq!(
        read.capabilities().collect::<Vec<_>>(),
        [Capability::CompleteReferences, Capability::Overlays]
    );
    assert_eq!(
        unread.capabilities().collect::<Vec<_>>(),
        [Capability::Overlays]
    );
}

#[test]
fn a_command_fix_needs_its_program() {
    let kind = FixKind::Command(Box::new(CommandFix {
        program: program("gofmt"),
        scope: None,
    }));

    assert_eq!(fix(kind).requirements(None).program(), Some("gofmt"));
}

#[test]
fn a_model_fix_needs_an_agent() {
    let model = fix(FixKind::Model(ModelFix {
        prompt: None,
        scope: None,
    }));

    assert!(
        model
            .requirements(None)
            .contains(&Requirement::Model(Task::Agent))
    );
}

#[test]
fn each_kind_of_fix_says_how_far_it_goes() {
    let scopes: Vec<_> = [
        cel_fix("[]"),
        FixKind::Command(Box::new(CommandFix {
            program: program("gofmt"),
            scope: None,
        })),
        FixKind::Model(ModelFix {
            prompt: None,
            scope: None,
        }),
    ]
    .into_iter()
    .map(|kind| (kind.name(), kind.block().scope(FixScope::Files)))
    .collect();

    assert_eq!(
        scopes,
        [
            ("cel", FixScope::References),
            ("command", FixScope::File),
            ("model", FixScope::References),
        ]
    );
    let names: Vec<_> = scopes.iter().map(|(name, _)| *name).collect();
    assert_eq!(names, BLOCK_TYPES);
}

#[test]
fn the_requirements_of_a_rule_without_a_language_leave_the_capabilities_out() {
    let rule = lighthouse_test_support::bundled()
        .rule("core/formatted")
        .expect("a bundled rule that runs a program");

    let all = rule.check_requirements(None, None);
    let go = rule.check_requirements(Some("go"), None);

    assert_eq!(all.capabilities().count(), 0);
    assert_eq!(all.program().is_some(), go.program().is_some());
    assert!(
        rule.fix_requirements(None, None)
            .capabilities()
            .next()
            .is_none()
    );
}

#[test]
fn a_rule_with_no_fix_has_the_fix_by_model_the_project_may_give_it() {
    let rule = lighthouse_test_support::bundled()
        .rules()
        .find(|rule| rule.has_check() && rule.fixes().next().is_none())
        .expect("a bundled rule that has a check and no fix");

    let by_model = rule.fix_by_model();

    assert_eq!(by_model.kind.name(), "model");
    assert_eq!(by_model.safety, Safety::Unsafe);
}

#[test]
fn asks_model_is_a_model_check_in_any_block() {
    let bundled = lighthouse_test_support::bundled();
    let asking: Vec<_> = bundled.rules().filter(|rule| rule.asks_model()).collect();

    assert!(asking.iter().all(|rule| {
        rule.checks()
            .any(|check| matches!(check.kind.name(), "model"))
    }));
}

#[test]
fn block_of_each_kind_answers_to_its_own_name() {
    let checks = [
        CheckKind::Cel(CelCheck {
            select: None,
            variables: Vec::new(),
            condition: "true".to_owned(),
            message: "m".to_owned(),
            evidence: Default::default(),
            at: None,
            identity: None,
            abstain: None,
            prompt: None,
        }),
        CheckKind::Model(ModelCheck::default()),
        CheckKind::Command(CommandCheck {
            program: program("gofmt"),
            files: Vec::new(),
        }),
    ];

    let names: Vec<_> = checks.iter().map(|kind| kind.block().name()).collect();

    assert_eq!(names, ["cel", "model", "command"]);
    assert!(names.iter().all(|name| BLOCK_TYPES.contains(name)));
    assert_eq!(names.len(), BLOCK_TYPES.len());
    assert!(!checks[1].block().deterministic());
    assert!(!checks[2].block().names_files());
}

/// A rule about symbols with the fields of `blocks` in its spec.
fn ruled(blocks: Value) -> Rule {
    let mut spec = json!({
        "title": "Probe", "context": "A probe.", "scope": { "subject": "symbol" },
        "requirement": "A probe MUST hold."
    });
    spec.as_object_mut()
        .expect("an object")
        .extend(blocks.as_object().expect("an object").clone());
    serde_json::from_value(json!({
        "apiVersion": "lighthouse/v1alpha1", "kind": "Rule",
        "metadata": { "name": "local/probe" }, "spec": spec
    }))
    .expect("a rule")
}

#[test]
fn rule_spec_orders() {
    let env = cel();
    let checking = |condition: &str| json!({ "type": "cel", "where": condition, "message": "m" });
    let editing = |edits: &str| json!({ "safety": "unsafe", "type": "cel", "edits": edits });
    let check = || checking("object.n > 1");
    let moving = || editing("[move(symbol, after(symbol))]");
    let across = || editing("[move(symbol, end(object.file))]");
    let abstaining =
        json!({ "type": "cel", "where": "object.n > 1", "abstain": "true", "message": "m" });

    for edits in [moving(), editing("[reorder([symbol])]")] {
        assert!(ruled(json!({ "check": check(), "fix": edits })).orders(&env));
    }

    for (case, blocks) in [
        ("no check", json!({ "fix": moving() })),
        ("no fix", json!({ "check": check() })),
        (
            "a fix that keeps the order",
            json!({ "check": check(), "fix": editing("[remove(symbol)]") }),
        ),
        (
            "a model's check",
            json!({ "check": { "type": "model" }, "fix": moving() }),
        ),
        (
            "a command's check",
            json!({ "check": { "type": "command", "command": ["gofmt"] }, "fix": moving() }),
        ),
        (
            "nothing to select",
            json!({ "scope": { "subject": "project" }, "check": check(), "fix": moving() }),
        ),
        (
            "an abstain",
            json!({ "check": abstaining, "fix": moving() }),
        ),
        (
            "a condition that is never true",
            json!({ "check": checking("false"), "fix": moving() }),
        ),
        (
            "a move to the start of a file",
            json!({ "check": check(), "fix": editing("[move(symbol, start(object.file))]") }),
        ),
        (
            "a move to the end of a file",
            json!({ "check": check(), "fix": across() }),
        ),
        (
            "a language's move across files",
            json!({ "check": check(), "fix": moving(), "languages": { "go": { "fix": across() } } }),
        ),
        (
            "a language's model",
            json!({ "check": check(), "fix": moving(), "languages": { "go": { "check": { "type": "model" } } } }),
        ),
    ] {
        assert!(!ruled(blocks).orders(&env), "{case}");
    }
}

#[test]
fn rule_spec_model_decides() {
    let checking = |check: Value| ruled(json!({ "check": check })).model_decides();
    let cel = |abstain: Option<&str>| {
        let mut check = json!({ "type": "cel", "where": "object.n > 1", "message": "m" });
        if let Some(abstain) = abstain {
            check["abstain"] = json!(abstain);
        }
        check
    };

    assert!(checking(json!({ "type": "model" })));
    assert!(checking(cel(Some("object.n == 1"))));
    assert!(!checking(cel(None)));
    assert!(!checking(
        json!({ "type": "command", "command": ["gofmt"] })
    ));
}
