//! A rule checked against the rules in force: nothing is written, the
//! rules that report everything it does are told as implying it, a changed
//! rule where it reports otherwise,
//! and what proof there is of an order contradiction is a CLI matter.

use std::path::Path;

use lighthouse_report::Detail;
use lighthouse_session::consistency::{
    self, Bound, CheckVerdict, Contradiction, Refused, RuleCheck, Target,
};
use serde_json::{Value, json};

use crate::fixture::{UNSANDBOXED, project, project_with, session, write};

/// How many files the project has beyond the one its rule fails.
const NOTES: usize = 25;

/// The fewest subjects a comparison says something about.
const MIN_SUBJECTS: usize = 5;

/// A rule that fails the same files as `local/short` under another name.
fn again() -> Value {
    json!({
        "kind": "Rule",
        "metadata": { "name": "local/also-short" },
        "spec": {
            "title": "Notes stay short",
            "context": "Notes are read at a glance.",
            "scope": { "subject": "file" },
            "requirement": "A note MUST NOT run past two lines.",
            "severity": "warn",
            "check": {
                "type": "cel",
                "select": "file",
                "where": "object.path.endsWith(\".txt\") && object.lines > 2",
                "message": "{{ object.path }} is too long"
            },
            "examples": [
                { "name": "long", "language": "text", "kind": "invalid",
                  "files": [{ "path": "a.txt", "body": "a\nb\nc\n" }], "expect": [{ "line": 1 }] },
                { "name": "short", "language": "text", "kind": "valid",
                  "files": [{ "path": "a.txt", "body": "a\nb\n" }] }
            ]
        }
    })
}

/// [`again`] under the name `local/<name>`, failing notes of more than
/// `lines` lines.
fn longer_than(name: &str, lines: usize) -> Value {
    let mut rule = again();
    rule["metadata"]["name"] = json!(format!("local/{name}"));
    rule["spec"]["check"]["where"] = json!(format!(
        "object.path.endsWith(\".txt\") && object.lines > {lines}"
    ));
    let note = |count: usize| "a\n".repeat(count);
    rule["spec"]["examples"][0]["files"][0]["body"] = json!(note(lines + 1));
    rule["spec"]["examples"][1]["files"][0]["body"] = json!(note(lines));
    rule
}

/// Writes files of `body` enough to compare rules on.
fn notes(dir: &Path, extension: &str, body: &str) {
    for n in 1..MIN_SUBJECTS {
        write(dir, &format!("note-{n}.{extension}"), body);
    }
}

fn checked(dir: &Path, target: Target) -> RuleCheck {
    consistency::check_rule(&session(dir), target, Detail::Compact).unwrap()
}

/// The lines of what implies the rule checked.
fn implied(check: &RuleCheck) -> Vec<String> {
    let rule = &check.rule;
    check
        .implied_by
        .iter()
        .map(|c| c.implied_line(rule))
        .collect()
}

fn write_rule(dir: &Path, name: &str, rule: &Value) {
    let mut rule = rule.clone();
    rule["apiVersion"] = json!("lighthouse/v1alpha1");
    let text = serde_json::to_string(&rule).unwrap();
    write(dir, &format!(".lighthouse/rules/{name}.yaml"), &text);
}

#[test]
fn a_stricter_copy_is_implied_and_the_looser_rule_is_not() {
    let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
    write_rule(dir.path(), "longer", &longer_than("longer", 4));
    for n in 0..NOTES {
        write(dir.path(), &format!("note-{n}.txt"), &"a\n".repeat(5));
    }

    let longer = checked(dir.path(), Target::Id("local/longer".to_owned()));
    let short = checked(dir.path(), Target::Id("local/short".to_owned()));

    assert_eq!(
        longer.verdict,
        CheckVerdict::Independent,
        "an example that breaks another rule does not fail"
    );
    let n = NOTES;
    assert_eq!(
        implied(&longer),
        [format!(
            "implied by local/short [text]: it reports all {n} subject(s) of local/longer; no witness in {n} subject(s)"
        )]
    );
    assert_eq!(longer.implied_by[0].only_there, ["a.txt:1"]);
    assert!(implied(&short).is_empty(), "{:?}", short.implied_by);
}

#[test]
fn too_few_subjects_say_nothing_of_what_implies() {
    let dir = project("warn");

    let check = checked(dir.path(), Target::Document(longer_than("longer", 2)));

    assert!(check.implied_by.is_empty(), "{:?}", check.implied_by);
}

#[test]
fn a_rule_is_compared_at_the_params_of_the_project() {
    let dir = project_with(
        "warn",
        "\"local/limit\" = { level = \"warn\", params = { max = 5 } }\n",
    );
    let mut limit = longer_than("limit", 1);
    limit["spec"]["params"] = json!({ "properties": {
        "max": { "type": "integer", "default": 1, "description": "Lines." }
    } });
    limit["spec"]["check"]["where"] =
        json!("object.path.endsWith(\".txt\") && object.lines > params.max");
    write_rule(dir.path(), "limit", &limit);
    for n in 0..MIN_SUBJECTS {
        write(dir.path(), &format!("note-{n}.txt"), "a\na\na\n");
    }

    let check = checked(dir.path(), Target::Document(longer_than("longer", 2)));

    let by: Vec<_> = check.implied_by.iter().map(|c| c.with.as_str()).collect();
    assert_eq!(
        by,
        ["local/short"],
        "at its own default `local/limit` reports them too"
    );
}

#[test]
fn a_model_rule_is_undecided_and_implies_nothing() {
    let dir = project_with("warn", "\"local/peer\" = \"warn\"\n");
    let mut peer = again();
    peer["metadata"]["name"] = json!("local/peer");
    peer["spec"]["check"] = json!({ "type": "model", "select": "file" });
    write_rule(dir.path(), "peer", &peer);
    notes(dir.path(), "txt", "a\na\na\n");

    let other = checked(dir.path(), Target::Document(again()));
    let own = checked(dir.path(), Target::Id("local/peer".to_owned()));

    assert_eq!(other.undecided, ["local/peer"]);
    let by: Vec<_> = other.implied_by.iter().map(|c| c.with.as_str()).collect();
    assert_eq!(by, ["local/short"]);
    assert_eq!(own.verdict, CheckVerdict::Undecided);
    assert_eq!(own.reason.as_deref(), Some("only a model decides it"));
    assert_eq!(own.code(), 0);
}

#[test]
fn a_rule_a_model_decides_part_of_says_which_part() {
    let dir = project("warn");
    let mut abstaining = longer_than("quiet", 9);
    abstaining["spec"]["check"]["abstain"] = json!("object.lines == 2");
    let mut mixed = longer_than("mixed", 9);
    mixed["spec"]["languages"] = json!({
        "text": {},
        "yaml": { "check": { "type": "model", "select": "file" } }
    });

    let abstaining = checked(dir.path(), Target::Document(abstaining));
    let mixed = checked(dir.path(), Target::Document(mixed));

    assert_eq!(
        abstaining.reason.as_deref(),
        Some(
            "it reports nothing in the project at the project's params, and a model decides what its check leaves"
        )
    );
    assert_eq!(
        mixed.reason.as_deref(),
        Some("a model decides part of it, and such a rule is not compared")
    );
}

#[test]
fn a_rule_without_a_check_is_said_to_have_none() {
    let dir = project("warn");
    let mut written = longer_than("written", 9);
    for key in ["check", "severity"] {
        written["spec"].as_object_mut().unwrap().remove(key);
    }

    let check = checked(dir.path(), Target::Document(written));

    assert_eq!(check.verdict, CheckVerdict::Undecided, "{check:?}");
    assert_eq!(check.reason.as_deref(), Some("it has no check"));
}

#[test]
fn a_command_that_reports_nothing_leaves_the_rule_undecided() {
    let dir = project_with("warn", UNSANDBOXED);
    let mut quiet = again();
    quiet["metadata"]["name"] = json!("local/quiet");
    quiet["spec"]["check"] = json!({ "type": "command", "command": ["true"] });

    let check = checked(dir.path(), Target::Document(quiet));

    assert_eq!(check.verdict, CheckVerdict::Undecided, "{check:?}");
    assert_eq!(check.reason.as_deref(), Some("a command decides it"));
}

#[test]
fn an_abstaining_rule_is_compared_and_undecided() {
    let dir = project_with("warn", "\"local/unsure\" = \"warn\"\n");
    let mut unsure = longer_than("unsure", 2);
    unsure["spec"]["check"]["abstain"] = json!("object.lines == 2");
    write_rule(dir.path(), "unsure", &unsure);
    notes(dir.path(), "txt", "a\na\na\n");

    let check = checked(dir.path(), Target::Document(again()));

    assert_eq!(check.undecided, ["local/unsure"]);
    let by: Vec<_> = check.implied_by.iter().map(|c| c.with.as_str()).collect();
    assert_eq!(
        by,
        ["local/short", "local/unsure"],
        "what `where` decides is compared"
    );
}

#[test]
fn a_finding_a_directive_allows_still_counts() {
    let dir = tempfile::tempdir().unwrap();
    let yaml = lighthouse_test_support::entry(&lighthouse_test_support::lang_yaml());
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [{yaml}]\n[rules]\n\"local/peer\" = \"warn\"\n"
        )),
    );
    let marked = |name: &str| {
        let mut rule = longer_than(name, 1);
        rule["spec"]["check"]["where"] =
            json!("object.path.endsWith(\".yaml\") && object.lines > 1");
        rule["spec"]["examples"] = json!([{ "name": "long", "language": "yaml", "kind": "invalid",
            "files": [{ "path": "a.yaml", "body": "a: 1\nb: 2\n" }], "expect": [{ "line": 1 }] },
            { "name": "short", "language": "yaml", "kind": "valid",
              "files": [{ "path": "a.yaml", "body": "a: 1\n" }] }]);
        rule
    };
    write_rule(dir.path(), "peer", &marked("peer"));
    write(
        dir.path(),
        "b.yaml",
        "# lighthouse:disable local/peer -- kept\na: 1\nb: 2\n",
    );
    notes(dir.path(), "yaml", "a: 1\nb: 2\n");

    let check = checked(dir.path(), Target::Document(marked("mine")));

    assert_eq!(check.implied_by.len(), 1, "{check:?}");
    assert_eq!(check.implied_by[0].subjects, MIN_SUBJECTS);
}

#[test]
fn a_changed_operator_names_the_place() {
    let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
    write_rule(dir.path(), "longer", &longer_than("longer", 2));
    let mut looser = longer_than("longer", 2);
    looser["spec"]["check"]["where"] = json!("object.path.endsWith(\".txt\") && object.lines >= 2");

    let check = checked(dir.path(), Target::Document(looser));

    let lines: Vec<_> = check.changed.iter().map(|c| c.changed_line()).collect();
    assert_eq!(
        lines,
        ["changed [text]: 1 of 3 subject(s) differ: example short a.txt:1 only now"]
    );
}

#[test]
fn examples_the_two_versions_name_alike_are_two_subjects() {
    let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
    write_rule(dir.path(), "longer", &longer_than("longer", 2));
    // Both call their invalid example `long`, of other files: the old one's
    // three lines are no longer reported, the new one's five still are.
    let tighter = longer_than("longer", 4);

    let check = checked(dir.path(), Target::Document(tighter));

    let lines: Vec<_> = check.changed.iter().map(|c| c.changed_line()).collect();
    assert_eq!(
        lines,
        [
            "changed [text]: 3 of 4 subject(s) differ: a.txt:1 no longer, example short a.txt:1 no longer, example long a.txt:1 no longer"
        ]
    );
}

#[test]
fn a_version_only_a_model_decides_is_not_compared() {
    let mut judged = longer_than("longer", 2);
    judged["spec"]["check"] = json!({ "type": "model", "select": "file" });
    for (in_force, document) in [
        (longer_than("longer", 2), judged.clone()),
        (judged, longer_than("longer", 2)),
    ] {
        let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
        write_rule(dir.path(), "longer", &in_force);

        let check = checked(dir.path(), Target::Document(document));

        assert!(check.changed.is_empty(), "{:?}", check.changed);
    }
}

#[test]
fn a_version_that_judges_alike_says_nothing_of_a_change() {
    let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
    write_rule(dir.path(), "longer", &longer_than("longer", 2));
    let mut retitled = longer_than("longer", 2);
    retitled["spec"]["title"] = json!("Notes stay shorter");

    let check = checked(dir.path(), Target::Document(retitled));

    assert!(check.changed.is_empty(), "{:?}", check.changed);
}

#[test]
fn examples_say_nothing_of_what_implies() {
    let dir = project("warn");
    write(dir.path(), "a.txt", "a\n");
    let mut longer = longer_than("longer", 2);
    let examples = longer["spec"]["examples"].as_array_mut().unwrap();
    for n in 1..MIN_SUBJECTS {
        let mut again = examples[0].clone();
        again["name"] = json!(format!("long-{n}"));
        examples.push(again);
    }

    let check = checked(dir.path(), Target::Document(longer));

    assert!(check.implied_by.is_empty(), "{:?}", check.implied_by);
    assert_eq!(check.verdict, CheckVerdict::Undecided);
}

#[test]
fn the_examples_of_two_versions_run_at_the_params_of_the_project() {
    let dir = project_with(
        "warn",
        "\"local/limit\" = { level = \"warn\", params = { max = 5 } }\n",
    );
    let limit = |holds: &str| {
        let mut rule = longer_than("limit", 1);
        rule["spec"]["params"] = json!({ "properties": {
            "max": { "type": "integer", "default": 1, "description": "Lines." }
        } });
        rule["spec"]["check"]["where"] = json!(format!(
            "object.path.endsWith(\".txt\") && object.lines {holds} params.max"
        ));
        rule["spec"]["examples"][0]["files"][0]["body"] = json!("a\n".repeat(5));
        rule["spec"]["examples"][0]["params"] = json!({ "max": 1 });
        rule
    };
    write_rule(dir.path(), "limit", &limit(">"));

    let check = checked(dir.path(), Target::Document(limit(">=")));

    let lines: Vec<_> = check.changed.iter().map(|c| c.changed_line()).collect();
    assert_eq!(
        lines,
        ["changed [text]: 1 of 1 subject(s) differ: example long a.txt:1 only now"]
    );
}

#[test]
fn examples_that_differ_in_their_attributes_are_two_examples() {
    let dir = project_with("warn", "\"local/sized\" = \"warn\"\n");
    write(
        dir.path(),
        ".lighthouse/rules/size.yaml",
        "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: local/size\nspec:\n  subject: file\n  field: size\n  description: A size.\n  params:\n    properties:\n      n: { type: integer, default: 0, description: The size. }\n  value:\n    type: cel\n    expression: 'params.n'\n",
    );
    let sized = |over: u64| {
        let mut rule = longer_than("sized", 1);
        rule["spec"]["check"]["where"] = json!(format!(
            "request.file.size > {over} && object.path.endsWith(\".txt\")"
        ));
        let example = |name: &str, kind: &str, n: u64| {
            let expect = if kind == "invalid" {
                json!([{ "line": 1 }])
            } else {
                json!([])
            };
            json!({ "name": name, "language": "text", "kind": kind, "expect": expect,
                "attributes": { "local/size": { "n": n } },
                "files": [{ "path": "a.txt", "body": "a" }] })
        };
        rule["spec"]["examples"] = json!([
            example("two", "invalid", 2),
            example("one", if over == 0 { "invalid" } else { "valid" }, 1),
            example("none", "valid", 0),
        ]);
        rule
    };
    write_rule(dir.path(), "sized", &sized(0));

    let check = checked(dir.path(), Target::Document(sized(1)));

    let lines: Vec<_> = check.changed.iter().map(|c| c.changed_line()).collect();
    assert_eq!(
        lines,
        ["changed [text]: 1 of 2 subject(s) differ: example one a.txt:1 no longer"],
        "{check:?}"
    );
}

#[test]
fn an_example_only_the_old_version_has_and_no_plugin_runs_is_told() {
    let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
    let mut old = longer_than("longer", 2);
    let examples = old["spec"]["examples"].as_array_mut().unwrap();
    for name in ["one", "two"] {
        // CEL is written inside YAML, which the fixture lists no plugin for.
        examples.push(json!({ "name": name, "language": "cel", "kind": "valid",
            "files": [{ "path": format!("{name}.yaml"), "body": "" }] }));
    }
    write_rule(dir.path(), "longer", &old);

    let check = checked(dir.path(), Target::Document(longer_than("longer", 3)));

    assert!(
        check.incomplete.contains(
            &"2 example(s) need a plugin the project lacks and were not compared".to_owned()
        ),
        "{check:?}"
    );
}

#[test]
fn an_equal_rewrite_says_how_many_it_looked_at() {
    let dir = project_with("warn", "\"local/longer\" = \"warn\"\n");
    write_rule(dir.path(), "longer", &longer_than("longer", 2));
    let mut same = longer_than("longer", 2);
    same["spec"]["check"]["where"] = json!("object.lines >= 3 && object.path.endsWith(\".txt\")");

    let check = checked(dir.path(), Target::Document(same));

    let lines: Vec<_> = check.changed.iter().map(|c| c.changed_line()).collect();
    assert_eq!(
        lines,
        ["changed [text]: no witness of a change in 2 subject(s); too few to tell"]
    );
}

#[test]
fn a_change_with_no_subject_says_so() {
    let dir = project_with("warn", "\"local/quiet\" = \"warn\"\n");
    let mut quiet = longer_than("quiet", 9);
    quiet["spec"]["examples"][0]["files"][0]["body"] = json!("a\n");
    write_rule(dir.path(), "quiet", &quiet);
    quiet["spec"]["check"]["where"] = json!("object.path.endsWith(\".txt\") && object.lines > 10");

    let check = checked(dir.path(), Target::Document(quiet));

    let lines: Vec<_> = check.changed.iter().map(|c| c.changed_line()).collect();
    assert_eq!(lines, ["changed [text]: no subject to compare"]);
}

#[test]
fn a_rule_of_the_catalog_is_checked_as_it_is() {
    let dir = project("warn");

    let checked = consistency::check_rule(
        &session(dir.path()),
        Target::Id("local/short".to_owned()),
        Detail::Compact,
    )
    .unwrap();

    assert_eq!(checked.rule, "local/short");
    assert_eq!(checked.verdict, CheckVerdict::Independent);
}

#[test]
fn an_unknown_rule_or_a_document_that_is_not_one_is_an_error() {
    let dir = project("warn");
    let session = session(dir.path());

    assert!(
        consistency::check_rule(
            &session,
            Target::Id("nope/nope".to_owned()),
            Detail::Compact
        )
        .is_err()
    );
    assert!(
        consistency::check_rule(
            &session,
            Target::Document(json!({ "kind": "Project" })),
            Detail::Compact
        )
        .is_err()
    );
    assert!(
        consistency::check_rule(
            &session,
            Target::Document(json!({ "kind": "Rule", "metadata": { "name": "design/x" } })),
            Detail::Compact
        )
        .is_err(),
        "only a local rule is a document"
    );
}

fn contradiction(with: &[&str], resolved_by: Option<&str>) -> Contradiction {
    Contradiction {
        language: "go".to_owned(),
        with: with.iter().map(|w| (*w).to_owned()).collect(),
        witness: json!({ "shape": "a public type A, a public function B" }),
        resolved_by: resolved_by.map(str::to_owned),
    }
}

#[test]
fn refused() {
    let mut check = blank();
    check.rule = "local/new".to_owned();
    check.contradicts = vec![contradiction(&["local/a"], None)];
    let found = check.introduced_since(None);

    let refused = Refused::new(&check, &found, None);

    assert_eq!(refused.found.len(), 1);
    assert_eq!(
        refused.to_string(),
        format!(
            "`local/new` was not written, it contradicts the rules in force:\n{}",
            contradiction(&["local/a"], None).told()
        )
    );
}

#[test]
fn refused_old_incomplete() {
    let mut check = blank();
    check.rule = "local/new".to_owned();
    check.contradicts = vec![contradiction(&["local/a"], None)];
    let mut was = blank();
    was.incomplete = vec!["go: the search was cut off".to_owned()];
    let found = check.introduced_since(Some(&was));

    let refused = Refused::new(&check, &found, Some(&was));

    assert!(
        refused
            .to_string()
            .contains("the old version could not be searched in full (go: the search was cut off)"),
        "{refused}"
    );
    assert!(
        refused
            .check
            .incomplete
            .contains(&"the old version could not be searched in full".to_owned())
    );
}

#[test]
fn contradiction_told() {
    let told = contradiction(&["local/a", "local/b"], None).told();

    assert_eq!(
        told,
        "contradicts [go] with local/a, local/b: on code shaped like a public type A, a public function B, no order satisfies them"
    );
    assert!(
        contradiction(&["local/a"], Some("local/a"))
            .told()
            .ends_with("; settled, local/a supersedes another")
    );
}

#[test]
fn rule_check_contradicted() {
    let mut check = blank();
    assert!(!check.contradicted());

    check.contradicts = vec![contradiction(&["local/a"], Some("local/a"))];
    assert!(!check.contradicted(), "a rule settles it");

    check.contradicts = vec![contradiction(&["local/a"], None)];
    assert!(check.contradicted());
}

#[test]
fn rule_check_introduced_since() {
    let mut now = blank();
    now.contradicts = vec![
        contradiction(&["local/a"], None),
        contradiction(&["local/b"], None),
        contradiction(&["local/c"], Some("local/c")),
    ];
    let mut was = blank();
    was.contradicts = vec![contradiction(&["local/a"], None)];

    let new = now.introduced_since(Some(&was));

    assert_eq!(new.len(), 1, "{new:?}");
    assert_eq!(new[0].with, ["local/b"]);
    assert_eq!(
        now.introduced_since(None).len(),
        2,
        "a created one has no past"
    );
}

#[test]
fn rule_check_introduced_since_reopened() {
    let mut now = blank();
    now.contradicts = vec![contradiction(&["local/a"], None)];
    let mut was = blank();
    was.contradicts = vec![contradiction(&["local/a"], Some("local/new"))];

    let new = now.introduced_since(Some(&was));

    assert_eq!(
        new.len(),
        1,
        "a settled one that is reopened is new: {new:?}"
    );
}

#[test]
fn rule_check_notice() {
    let mut check = blank();
    assert_eq!(check.notice(), None);

    check.conflicts = vec![conflict()];
    check.incomplete = vec!["go: no renderer".to_owned()];
    let told = check.notice().unwrap();

    assert!(told.contains("conflicts with local/short (ok)"), "{told}");
    assert!(told.contains("not searched: go: no renderer"), "{told}");
}

#[test]
fn rule_check_worst_verdict() {
    let mut check = blank();
    assert_eq!(check.worst_verdict(), CheckVerdict::Independent);

    check.conflicts = vec![conflict()];
    assert_eq!(check.worst_verdict(), CheckVerdict::Conflicts);

    check.incomplete = vec!["go: no renderer".to_owned()];
    assert_eq!(check.worst_verdict(), CheckVerdict::Incomplete);
}

#[test]
fn check_rule() {
    let dir = project("warn");

    let checked = consistency::check_rule(
        &session(dir.path()),
        Target::Id("local/short".to_owned()),
        Detail::Full,
    )
    .unwrap();

    assert_eq!(checked.rule, "local/short");
}

#[test]
fn rule_check() {
    let dir = project("warn");

    let checked = consistency::check_rule(
        &session(dir.path()),
        Target::Document(again()),
        Detail::Compact,
    )
    .unwrap();

    let told = serde_json::to_value(&checked).unwrap();
    assert_eq!(told["rule"], "local/also-short");
    // Proven implication is not computed, and what a list holds says how it
    // was reached.
    assert!(told.get("implied").is_none(), "{told}");
    assert!(told.get("basis").is_none(), "{told}");
    assert!(told.get("bounded").is_none(), "told only when searched");
}

#[test]
fn scope() {
    let dir = project("warn");

    let checked = consistency::check_rule(
        &session(dir.path()),
        Target::Id("design/top-down-order".to_owned()),
        Detail::Compact,
    )
    .unwrap();

    for scope in &checked.bounded {
        assert!(scope.declarations >= 2, "{scope:?}");
        assert!(!scope.language.is_empty());
    }
}

#[test]
fn rule_check_code() {
    let dir = project("warn");

    let checked = consistency::check_rule(
        &session(dir.path()),
        Target::Document(again()),
        Detail::Compact,
    )
    .unwrap();

    assert_eq!(checked.code(), 0);
}

#[test]
fn overlay() {
    let dir = project("warn");

    let (candidate, id) =
        consistency::overlay(&session(dir.path()), Target::Document(again())).unwrap();

    assert_eq!(id, "local/also-short");
    assert!(candidate.catalog.rule(&id).is_some());
    assert!(
        !dir.path()
            .join(".lighthouse/rules/also-short.yaml")
            .exists(),
        "the layer is in memory"
    );
}

#[test]
fn undecided() {
    let dir = project("warn");
    let (candidate, id) =
        consistency::overlay(&session(dir.path()), Target::Document(again())).unwrap();
    let rule = candidate.catalog.rule(&id).unwrap();

    let told = consistency::undecided(&candidate, rule).unwrap();

    assert!(told.is_empty(), "no enabled rule is a model's");
}

#[test]
fn held_to() {
    let dir = project("warn");
    let (candidate, id) =
        consistency::overlay(&session(dir.path()), Target::Document(again())).unwrap();
    let rule = candidate.catalog.rule(&id).unwrap();

    let held = consistency::held_to(&candidate, rule, &["go"]);

    assert!(
        held.contains(&"design/top-down-order".to_owned()),
        "{held:?}"
    );
    assert!(!held.contains(&id), "never to itself");
    assert!(consistency::held_to(&candidate, rule, &[]).is_empty());
}

/// A check that found nothing.
fn blank() -> RuleCheck {
    RuleCheck {
        rule: "local/x".to_owned(),
        ..RuleCheck::default()
    }
}

fn conflict() -> consistency::Conflict {
    consistency::Conflict {
        language: "text".to_owned(),
        found: lighthouse_engine::Conflict {
            rule: "local/again".to_owned(),
            with: "local/short".to_owned(),
            example: "ok".to_owned(),
            introduced: false,
            places: vec!["a.txt:1".to_owned()],
            message: "too long".to_owned(),
        },
    }
}

#[test]
fn a_conflict_an_example_declares_is_told_as_a_record() {
    let dir = project("warn");
    let mut document = again();
    document["spec"]["check"]["where"] =
        json!("object.path.endsWith(\".txt\") && object.lines > 3");
    document["spec"]["examples"] = json!([
        { "name": "long", "language": "text", "kind": "invalid",
          "files": [{ "path": "a.txt", "body": "a\nb\nc\nd\n" }], "expect": [{ "line": 1 }] },
        { "name": "ok", "language": "text", "kind": "valid",
          "files": [{ "path": "a.txt", "body": "a\nb\nc\n" }],
          "conflicts": ["local/short"] }
    ]);

    let checked = consistency::check_rule(
        &session(dir.path()),
        Target::Document(document),
        Detail::Compact,
    )
    .unwrap();

    let told = serde_json::to_value(&checked.conflicts).unwrap();
    assert_eq!(told[0]["with"], "local/short", "{told}");
    assert_eq!(told[0]["example"], "ok");
    assert_eq!(told[0]["introduced"], false);
    assert_eq!(checked.verdict, CheckVerdict::Conflicts);
    assert_eq!(checked.code(), 0);
}

/// A rule about symbols that selects `select` in its own check and `symbol`
/// in the check its `text` language gives (when `own` is `function`).
fn selecting(name: &str, own: &str, language_block: bool) -> Value {
    let check = |select: &str, condition: &str| {
        json!({
            "type": "cel", "select": select, "where": condition, "message": "m"
        })
    };
    let mut spec = json!({
        "title": "Symbols", "context": "Symbols are judged.",
        "scope": { "subject": "symbol" },
        "requirement": "A symbol MUST NOT be.",
        "severity": "warn",
        "check": check(own, "false"),
        "languages": { "text": {} },
        "examples": [
            { "name": "bad", "language": "text", "kind": "invalid",
              "files": [{ "path": "a.txt", "body": "a" }], "expect": [{ "line": 1 }] },
            { "name": "good", "language": "text", "kind": "valid",
              "files": [{ "path": "a.txt", "body": "a" }] }
        ]
    });
    if language_block {
        spec["languages"]["text"] = json!({ "check": {
            "type": "cel", "where": "false", "message": "m"
        }});
    }
    json!({ "apiVersion": "lighthouse/v1alpha1", "kind": "Rule", "metadata": { "name": name }, "spec": spec })
}

#[test]
fn rules_are_compared_by_what_each_selects_in_a_language_they_share() {
    let dir = project_with("warn", "\"local/peer\" = \"warn\"\n");
    let mut peer = selecting("local/peer", "symbol", false);
    peer["spec"]["check"] = json!({ "type": "model", "select": "symbol" });
    let peer = serde_json::to_string(&peer).unwrap();
    write(dir.path(), ".lighthouse/rules/peer.yaml", &peer);
    let (candidate, id) = consistency::overlay(
        &session(dir.path()),
        Target::Document(selecting("local/mixed", "function", true)),
    )
    .unwrap();
    let rule = candidate.catalog.rule(&id).unwrap();

    let told = consistency::undecided(&candidate, rule).unwrap();

    assert_eq!(told, ["local/peer"]);
}

#[test]
fn bound() {
    let searched = lighthouse_engine::Bounded {
        declarations: 2,
        alphabet: "types".to_owned(),
        renderer: "go".to_owned(),
        params: Vec::new(),
    };
    let dir = project("warn");

    let told = Bound::from((&("go".to_owned(), searched), &*session(dir.path()).catalog));

    assert_eq!((told.language.as_str(), told.declarations), ("go", 2));
}

#[test]
fn a_line_both_versions_give_is_told_once() {
    let dir = project_with(
        "warn",
        &format!("\"local/broken\" = \"warn\"\n{UNSANDBOXED}"),
    );
    let broken = |most: usize| {
        let mut rule = longer_than("broken", 2);
        rule["spec"]["params"] = json!({ "properties": {
            "most": { "type": "integer", "default": most, "description": "Unused." }
        } });
        rule["spec"]["check"] = json!({ "type": "command", "command": ["false"] });
        let mut second = rule["spec"]["examples"][0].clone();
        second["name"] = json!("another");
        second["files"][0]["body"] = json!("b\n");
        rule["spec"]["examples"]
            .as_array_mut()
            .expect("examples")
            .push(second);
        rule
    };
    write_rule(dir.path(), "broken", &broken(1));

    let check = checked(dir.path(), Target::Document(broken(2)));

    let mut told = check.incomplete.clone();
    told.sort_unstable();
    told.dedup();
    assert_eq!(
        told.len(),
        check.incomplete.len(),
        "{:#?}",
        check.incomplete
    );
}
