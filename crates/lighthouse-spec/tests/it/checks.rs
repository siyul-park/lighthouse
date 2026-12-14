//! The providers a `check:` block can name, and what the types around them say.

use lighthouse_process::Policy;
use lighthouse_spec::{
    Batching, Catalog, Check, CheckKind, CommandCheck, Cwd, ModelCheck, Output, Point, Program,
    ProgramSpec, Rule, RuleStatus, Sandbox, Stdin, Subject, request,
};
use lighthouse_test_support::catalog::*;
use serde_json::json;

fn check(value: serde_json::Value) -> Result<Check, serde_json::Error> {
    serde_json::from_value(value)
}

fn bundled(id: &str) -> &'static Rule {
    lighthouse_test_support::bundled().rule(id).unwrap()
}

#[test]
fn check_is_deterministic_unless_a_model_answers_it() {
    let cel = check(json!({"type":"cel","select":"file","where":"true","message":"m"})).unwrap();
    assert!(cel.kind.deterministic());
    let model = Check::new(CheckKind::Model(ModelCheck::default()));
    assert!(!model.kind.deterministic());
}

#[test]
fn check_kind_name_is_the_type_as_written() {
    let cel = bundled("core/max-lines").check.as_ref().unwrap();
    assert_eq!(cel.kind.name(), "cel");
}

#[test]
fn there_is_no_builtin_check() {
    for value in [
        json!({"type":"builtin","id":"p/a"}),
        json!({"type":"builtin","op":"cycle","edge":"imports","level":"module"}),
    ] {
        let error = check(value).unwrap_err().to_string();
        assert!(error.contains("expected cel, command or model"), "{error}");
    }
}

#[test]
fn check_kind_deterministic_is_false_only_for_a_model() {
    let cel = check(json!({"type":"cel","select":"file","where":"true","message":"m"})).unwrap();
    assert!(cel.kind.deterministic());
    assert!(!CheckKind::Model(ModelCheck::default()).deterministic());
}

fn command(value: serde_json::Value) -> CommandCheck {
    match check(value).unwrap().kind {
        CheckKind::Command(command) => command,
        other => panic!("command expected, got {}", other.name()),
    }
}

#[test]
fn a_program_defaults_follow_its_output_and_its_binding_point() {
    let lines = Program::of(vec!["lint".into()]);
    assert_eq!(lines.output(Point::Check), Output::Lines);
    assert_eq!(lines.success(Point::Check), [0, 1]);
    assert_eq!(lines.output(Point::Fix), Output::Files);
    assert_eq!(lines.success(Point::Fix), [0]);
    assert_eq!(lines.output(Point::Verify), Output::Status);
    assert_eq!(lines.success(Point::Verify), [0]);
    assert_eq!(lines.timeout(Point::Check).as_secs(), 120);
    assert_eq!(lines.timeout(Point::Verify).as_secs(), 600);
    assert_eq!(lines.timeout(Point::Agent).as_secs(), 600);
}

#[test]
fn batching_follows_the_placeholders_of_the_command() {
    let batching =
        |args: &[&str]| Program::of(args.iter().map(|a| (*a).to_owned()).collect()).batching();
    assert_eq!(batching(&["lint", "{{ request.files }}"]), Batching::Files);
    assert_eq!(
        batching(&["lint", "{{ request.file.path }}"]),
        Batching::File
    );
    assert_eq!(batching(&["lint"]), Batching::Once);
}

#[test]
fn command_check_reads_the_program_fields_and_refuses_strays() {
    let ok = command(json!({
        "type": "command", "command": ["lint", "{{ request.files }}"], "success": [0, 2],
        "timeout": "5s", "output": "status", "files": ["**/*.go"],
        "env": {"TOKEN": "${TOKEN}"}, "sandbox": {"network": ["api.example.com"]}
    }));
    assert_eq!(ok.program.success, Some(vec![0, 2]));
    assert_eq!(ok.program.output, Some(Output::Status));
    assert_eq!(ok.files, ["**/*.go"]);
    assert_eq!(ok.program.env["TOKEN"], "${TOKEN}");
    assert!(check(json!({"type":"command","command":["x"],"where":"true"})).is_err());
    assert!(check(json!({"type":"command","command":["x"],"scope":"file"})).is_err());
    for gone in ["argv", "exitCodes", "select", "columns"] {
        let stray = check(json!({"type": "command", "command": ["x"], gone: []}));
        assert!(stray.is_err(), "`{gone}` is gone");
    }
}

fn load_check(fields: &str) -> Result<Catalog, String> {
    let spec = format!(
        "  severity: error\n  check:\n    type: command\n    command: [lint]\n{fields}  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{{ path: a.go, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: go\n      kind: valid\n      files: [{{ path: a.go, body: y }}]\n"
    );
    Catalog::from_files(rule_with(&spec), &lighthouse_test_support::cel())
        .map_err(|e| e.to_string())
}

#[test]
fn sarif_options_belong_to_sarif_output_and_name_sarif_levels() {
    let sarif = "    sarif: { rules: [\"govet:*\"], levels: [error, note] }\n";
    assert!(load_check(&format!("    output: sarif\n{sarif}")).is_ok());
    assert!(
        load_check(sarif)
            .unwrap_err()
            .contains("needs `output: sarif`")
    );
    let level = "    output: sarif\n    sarif: { levels: [fatal] }\n";
    assert!(load_check(level).unwrap_err().contains("SARIF levels"));
    let stray = "    output: sarif\n    sarif: { select: [x] }\n";
    assert!(load_check(stray).is_err());
    for unit in ["utf16CodeUnits", "unicodeCodePoints", "bytes"] {
        let columns = format!("    output: sarif\n    sarif: {{ columns: {unit} }}\n");
        assert!(load_check(&columns).is_ok(), "{unit}");
    }
    assert!(load_check("    output: sarif\n    sarif: { columns: chars }\n").is_err());
}

#[test]
fn a_check_prints_lines_sarif_or_a_status_and_nothing_else() {
    for output in ["lines", "sarif", "status"] {
        assert!(
            load_check(&format!("    output: {output}\n")).is_ok(),
            "{output}"
        );
    }
    for output in ["files", "stdout"] {
        let refused = load_check(&format!("    output: {output}\n")).unwrap_err();
        assert!(refused.contains("`output`"), "{refused}");
    }
}

#[test]
fn a_placeholder_the_binding_point_does_not_accept_is_refused_at_load() {
    let refused = |args: &str| {
        load_check("").map(drop).unwrap();
        let spec = format!(
            "  severity: error\n  check:\n    type: command\n    command: {args}\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{{ path: a.go, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: go\n      kind: valid\n      files: [{{ path: a.go, body: y }}]\n"
        );
        Catalog::from_files(rule_with(&spec), &lighthouse_test_support::cel())
            .map_err(|e| e.to_string())
    };
    for fine in [request::FILE, request::FILES, request::RULE] {
        assert!(refused(&format!("[lint, \"{fine}\"]")).is_ok(), "{fine}");
    }
    for (bad, hint) in [
        ("{model}", "not a placeholder"),
        (request::LINE, "not a placeholder"),
        ("{rule}", "it is `{{ request.rule.id }}` now"),
        ("{path}", "it is gone"),
        ("{file}", "it is `{{ request.file.path }}` now"),
    ] {
        let why = refused(&format!("[lint, \"{bad}\"]")).unwrap_err();
        assert!(why.contains(hint) && why.contains(bad), "{bad}: {why}");
    }
    let mixed = refused("[lint, \"--file={{ request.file.path }}\"]").unwrap_err();
    assert!(mixed.contains("fills a whole argument"), "{mixed}");
}

#[test]
fn model_check() {
    let ok = check(json!({"type":"model","where":"object.kind == 'type'","prompt":"Is it so?"}));
    assert!(ok.is_ok());
    assert!(check(json!({"type":"model"})).is_ok());
    assert!(check(json!({"type":"model","shots":"examples"})).is_err());
}

#[test]
fn rule_cel_check() {
    let own = bundled("core/max-lines");
    let unchecked = own.clone().map_spec(|mut s| {
        s.check = None;
        s
    });

    assert!(own.cel_check_in("go").is_some());
    assert!(unchecked.cel_check_in("go").is_none());
}

#[test]
fn rule_own_cel_check() {
    let own = bundled("core/max-lines");
    let formatted = bundled("core/formatted");

    assert!(own.own_cel_check().is_some());
    assert!(
        formatted.own_cel_check().is_none(),
        "it has no check of its own"
    );
}

#[test]
fn rule_spec_checks() {
    assert_eq!(bundled("core/max-lines").checks().count(), 1);
    assert_eq!(bundled("core/formatted").checks().count(), 4);
}

#[test]
fn rule_spec_fixes() {
    assert_eq!(bundled("core/formatted").fixes().count(), 4);
    assert_eq!(bundled("core/max-lines").fixes().count(), 0);
}

#[test]
fn rule_spec_primary_check() {
    let formatted = bundled("core/formatted");

    assert!(matches!(
        formatted.primary_check().unwrap().kind,
        CheckKind::Command(_)
    ));
}

#[test]
fn rule_spec_primary_fix() {
    assert!(bundled("core/formatted").primary_fix().is_some());
    assert!(bundled("core/max-lines").primary_fix().is_none());
}

#[test]
fn rule_spec_fix_safety_in() {
    use lighthouse_model::Safety;
    let formatted = bundled("core/formatted");

    assert_eq!(formatted.fix_safety_in(None, Some("go")), Safety::Safe);
    assert_eq!(formatted.fix_safety_in(None, Some("yaml")), Safety::Unsafe);
    assert_eq!(
        formatted.fix_safety_in(Some(Safety::Unsafe), Some("go")),
        Safety::Unsafe
    );
}

#[test]
fn rule_reference_with_tells_the_prompt_the_check_asks() {
    let told = bundled("core/max-lines").reference_with(Some("Is it long?".to_owned()));

    assert_eq!(told.prompt, "Is it long?");
}

#[test]
fn rule_spec_enforced_needs_an_accepted_status_and_a_check() {
    let rule = bundled("core/max-lines");
    assert!(rule.enforced());
    let proposed = rule.clone().map_spec(|mut s| {
        s.status = RuleStatus::Proposed;
        s
    });
    assert!(!proposed.enforced());
}

#[test]
fn status_enforced_is_true_only_for_accepted() {
    assert!(RuleStatus::Accepted.enforced());
    for status in [
        RuleStatus::Proposed,
        RuleStatus::Rejected,
        RuleStatus::Deprecated,
        RuleStatus::Superseded,
    ] {
        assert!(!status.enforced(), "{status}");
    }
}

#[test]
fn status_is_default_only_for_accepted() {
    assert!(RuleStatus::Accepted.is_default());
    assert!(!RuleStatus::Rejected.is_default());
}

#[test]
fn a_supersession_names_rules_that_exist_and_are_marked_superseded() {
    let two = |old_status: &str, supersedes: &str| {
        let old = format!("{SPEC}  status: {old_status}\n");
        let new = format!("{SPEC}  supersedes: [{supersedes}]\n");
        let mut files = base();
        files.insert("p/s/old.yaml".into(), rule("p/old", &old));
        files.insert("p/s/new.yaml".into(), rule("p/new", &new));
        files.insert(
            "p/pack.yaml".into(),
            pack("p", &[("s", &["a", "old", "new"])]),
        );
        Catalog::from_files(files, &lighthouse_test_support::cel())
    };
    assert!(two("superseded", "p/old").is_ok());
    let not_marked = two("accepted", "p/old").unwrap_err().to_string();
    assert!(not_marked.contains("superseded"), "{not_marked}");
    let missing = two("superseded", "p/nope").unwrap_err().to_string();
    assert!(missing.contains("no such rule"), "{missing}");
}

#[test]
fn a_command_cannot_be_a_placeholder() {
    let catalog = |argv: &str| {
        let spec = format!(
            "  severity: error\n  check:\n    type: command\n    command: {argv}\n  examples:\n    - name: bad\n      language: go\n      kind: invalid\n      files: [{{ path: a.go, body: x }}]\n      expect: [{{ line: 1 }}]\n    - name: good\n      language: go\n      kind: valid\n      files: [{{ path: a.go, body: y }}]\n"
        );
        Catalog::from_files(rule_with(&spec), &lighthouse_test_support::cel())
    };
    assert!(catalog("[lint, \"{{ request.file.path }}\"]").is_ok());
    let refused = catalog("[\"{{ request.file.path }}\"]")
        .unwrap_err()
        .to_string();
    assert!(refused.contains("cannot be a placeholder"), "{refused}");
}

#[test]
fn supersession_that_goes_round_in_a_circle_is_an_error_of_any_length() {
    let chain = |links: &[(&str, &str)]| {
        let mut files = base();
        let ids: Vec<&str> = links.iter().map(|(from, _)| *from).collect();
        for (from, to) in links {
            let name = from.rsplit('/').next().unwrap();
            let spec = format!("{SPEC}  status: superseded\n  supersedes: [{to}]\n");
            files.insert(format!("p/s/{name}.yaml"), rule(from, &spec));
        }
        let names: Vec<&str> = ids.iter().map(|i| i.rsplit('/').next().unwrap()).collect();
        let mut all = vec!["a"];
        all.extend(names);
        files.insert("p/pack.yaml".into(), pack("p", &[("s", &all)]));
        Catalog::from_files(files, &lighthouse_test_support::cel())
    };
    let three = chain(&[("p/b", "p/c"), ("p/c", "p/d"), ("p/d", "p/b")]);
    assert!(three.unwrap_err().to_string().contains("circle"));
}

#[test]
fn parse_template_splits_text_from_holes_and_refuses_an_open_hole() {
    use lighthouse_spec::{TemplatePart, parse_template};
    let parts = parse_template("a {{ x.y }} b").unwrap();
    assert_eq!(
        parts,
        [
            TemplatePart::Text("a ".into()),
            TemplatePart::Hole("x.y".into()),
            TemplatePart::Text(" b".into()),
        ]
    );
    assert!(parse_template("a {{ x").is_err());
    assert_eq!(parse_template("").unwrap(), []);
}

#[test]
fn a_program_shows_its_command_line_and_names_what_is_wrong_with_it() {
    let program = |args: &[&str]| Program::of(args.iter().map(|a| (*a).to_owned()).collect());

    assert_eq!(
        program(&["gofmt", "-l", "{{ request.files }}"]).shown(),
        "gofmt -l {{ request.files }}"
    );
    assert_eq!(
        program(&["gofmt", "{{ request.files }}"]).problem(Point::Check),
        None
    );
    assert!(
        program(&["lint", "{{ request.finding.line }}"])
            .problem(Point::Check)
            .unwrap()
            .contains("{{ request.finding.line }}")
    );
    assert!(
        program(&["{{ request.file.path }}"])
            .problem(Point::Fix)
            .is_some()
    );

    let filter = Program {
        stdin: Stdin::File,
        output: Some(Output::Stdout),
        ..program(&["gofmt"])
    };
    assert_eq!(filter.problem(Point::Fix), None);
    let unread = Program {
        stdin: Stdin::None,
        ..filter
    };
    assert!(unread.problem(Point::Fix).is_some());
}

#[test]
fn a_binding_point_accepts_its_placeholders_and_an_output_finds_or_changes() {
    use request::{FILE, FILES, LINE, RULE, SYMBOL};
    assert_eq!(Point::Check.accepts(), [FILE, FILES, RULE]);
    assert_eq!(Point::Fix.accepts(), [FILE, LINE, SYMBOL, RULE]);
    assert!(Point::Verify.accepts().is_empty());
    assert_eq!(Point::Agent.accepts(), ["{model}"]);
    for finds in [Output::Lines, Output::Sarif, Output::Status] {
        assert!(finds.finds(), "{finds:?}");
    }
    for changes in [Output::Files, Output::Stdout] {
        assert!(!changes.finds(), "{changes:?}");
    }
}

#[test]
fn a_program_adds_its_own_hosts_to_the_sandbox_of_the_project() {
    let project = Policy {
        enabled: true,
        network: vec!["api.project.test".to_owned()],
        write: Vec::new(),
        ..Policy::default()
    };
    let own = Program {
        sandbox: Some(Sandbox {
            network: vec!["api.own.test".to_owned()],
            write: Vec::new(),
        }),
        ..Program::of(vec!["lint".into()])
    };

    assert_eq!(
        own.policy(&project).network,
        ["api.project.test", "api.own.test"]
    );
    assert_eq!(
        Program::of(vec!["lint".into()]).policy(&project).network,
        ["api.project.test"]
    );
}

#[test]
fn a_program_is_a_list_or_a_table() {
    let list: ProgramSpec = serde_json::from_value(json!(["cargo", "test"])).unwrap();
    assert_eq!(
        list,
        ProgramSpec::Command(vec!["cargo".into(), "test".into()])
    );

    let table: ProgramSpec =
        serde_json::from_value(json!({"command": ["cargo", "test"], "stdin": "file"})).unwrap();
    let ProgramSpec::Program(table) = table else {
        panic!("a table is a program");
    };
    assert_eq!(table.stdin, Stdin::File);

    let wrong = serde_json::from_value::<ProgramSpec>(json!({"argv": ["cargo"]}));
    assert!(wrong.is_err());
}

#[test]
fn a_rule_of_the_catalog_as_it_ships_is_bundled_and_an_edited_one_is_not() {
    let shipped = bundled("core/formatted");
    assert!(shipped.bundled(lighthouse_test_support::bundled()));

    let mut value = serde_json::to_value(shipped).unwrap();
    value["spec"]["severity"] = json!("info");
    let edited: Rule = serde_json::from_value(value).unwrap();
    assert!(!edited.bundled(lighthouse_test_support::bundled()));
}

#[test]
fn file_fact() {
    assert_eq!(
        lighthouse_spec::file_fact("{{ request.file.edition }}"),
        Some("edition")
    );
    assert_eq!(lighthouse_spec::file_fact("{{ request.file.path }}"), None);
    assert_eq!(
        lighthouse_spec::file_fact("--edition={{ request.file.edition }}"),
        None
    );
    assert_eq!(lighthouse_spec::file_fact("{{ request.file. }}"), None);
    assert_eq!(
        lighthouse_spec::file_fact("{{ request.file.Edition }}"),
        None
    );
    assert_eq!(lighthouse_spec::file_fact("{{ request.file.a-b }}"), None);
}

#[test]
fn a_fact_of_a_file_is_a_placeholder_of_a_check_beside_its_files_and_of_a_fix() {
    let program = |args: &[&str]| Program::of(args.iter().map(|a| (*a).to_owned()).collect());
    let fact = "{{ request.file.edition }}";

    assert_eq!(
        program(&["fmt", "--edition", fact, "{{ request.files }}"]).problem(Point::Check),
        None
    );
    assert_eq!(
        program(&["fmt", fact, "{{ request.file.path }}"]).problem(Point::Check),
        None
    );
    let alone = program(&["fmt", fact]).problem(Point::Check).unwrap();
    assert!(
        alone.contains("needs `{{ request.file.path }}`, `{{ request.files }}` or `stdin: file`"),
        "{alone}"
    );
    let mixed = program(&[
        "fmt",
        "--edition={{ request.file.edition }}",
        "{{ request.files }}",
    ])
    .problem(Point::Check)
    .unwrap();
    assert!(mixed.contains("fills a whole argument"), "{mixed}");
    assert_eq!(program(&["fmt", fact]).problem(Point::Fix), None);
    for point in [Point::Verify, Point::Provider, Point::Agent] {
        let why = program(&["fmt", fact]).problem(point).unwrap();
        assert!(why.contains("is not a placeholder"), "{point}: {why}");
    }
}

#[test]
fn a_batch_tells_many_files_what_the_command_tells_one_and_cwd_file_needs_the_text_on_stdin() {
    let one = |batch: &[&str], stdin, cwd| Program {
        batch: batch.iter().map(|a| (*a).to_owned()).collect(),
        stdin,
        cwd,
        ..Program::of(vec!["fmt".to_owned()])
    };
    let ok = Program {
        independent: true,
        ..one(&["fmt", "{{ request.files }}"], Stdin::File, Cwd::File)
    };
    assert_eq!(ok.problem(Point::Check), None);
    assert_eq!(ok.together(), ["fmt", "{{ request.files }}"]);
    assert_eq!(one(&[], Stdin::File, Cwd::Root).together(), ["fmt"]);

    let dependent = one(&["fmt", "{{ request.files }}"], Stdin::File, Cwd::Root);
    assert!(
        dependent
            .problem(Point::Check)
            .unwrap()
            .contains("`independent`")
    );
    let no_stdin = one(&["fmt", "{{ request.files }}"], Stdin::None, Cwd::Root);
    assert!(
        no_stdin
            .problem(Point::Check)
            .unwrap()
            .contains("`stdin: file`")
    );
    let no_files = Program {
        independent: true,
        ..one(&["fmt"], Stdin::File, Cwd::Root)
    };
    assert!(
        no_files
            .problem(Point::Check)
            .unwrap()
            .contains("`{{ request.files }}`")
    );
    let fix = Program {
        independent: true,
        ..one(&["fmt", "{{ request.files }}"], Stdin::File, Cwd::Root)
    };
    assert!(fix.problem(Point::Fix).is_some());
    let cwd = one(&[], Stdin::None, Cwd::File);
    assert!(cwd.problem(Point::Check).unwrap().contains("`cwd: file`"));
    let many = Program {
        command: vec!["tidy".to_owned(), "{{ request.files }}".to_owned()],
        ..one(&[], Stdin::None, Cwd::File)
    };
    assert!(many.problem(Point::Check).unwrap().contains("`cwd: file`"));
    let named = Program {
        command: vec!["tidy".to_owned(), "{{ request.file.path }}".to_owned()],
        ..one(&[], Stdin::None, Cwd::File)
    };
    assert_eq!(named.problem(Point::Check), None);
}

#[test]
fn cwd_file_is_a_check_of_a_file_scope_rule_which_runs_for_one_file() {
    let program = Program {
        cwd: Cwd::File,
        ..Program::of(vec!["gcassert".to_owned(), "./...".to_owned()])
    };
    assert_eq!(program.problem_in(Point::Check, Subject::File), None);
    assert!(
        program
            .problem_in(Point::Check, Subject::Project)
            .unwrap()
            .contains("`cwd: file`")
    );
    // A fix has the file of its finding, not the scope of the rule.
    assert!(
        program
            .problem_in(Point::Fix, Subject::File)
            .unwrap()
            .contains("`cwd: file`")
    );
}
