//! `languages.<id>.check` and `.fix`: a full block that replaces the rule's
//! own for the files of a language, whatever its `type`.

use lighthouse_spec::{Catalog, CheckKind, FixKind};
use lighthouse_test_support::catalog::*;

fn loaded(files: Files) -> Result<Catalog, String> {
    Catalog::from_files(files, &lighthouse_test_support::cel()).map_err(|e| e.to_string())
}

fn rejected(files: Files, needle: &str) {
    let err = loaded(files).unwrap_err();
    assert!(err.contains(needle), "{err} should mention {needle}");
}

const EXAMPLES: &str = "  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: go
      kind: valid
      files: [{ path: a.go, body: y }]
";

const FIXED_EXAMPLES: &str = "  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, body: x }]
      expect: [{ line: 1 }]
      fixed: [{ path: a.go, body: y }]
    - name: good
      language: go
      kind: valid
      files: [{ path: a.go, body: y }]
";

const COMMAND: &str = "    type: command
    command: [tool, '{{ request.files }}']
    independent: true
    files: ['**/*.go']
";

const CEL: &str = "    type: cel
    select: file
    where: 'true'
    message: m
";

fn indented(block: &str, by: usize) -> String {
    let pad = " ".repeat(by);
    block.lines().map(|line| format!("{pad}{line}\n")).collect()
}

/// A rule whose own check is `own` (when there is one) and whose languages
/// are `languages`, each a line of `languages:`.
fn rule_of(own: Option<&str>, languages: &str) -> Files {
    let own = own.map(|c| format!("  check:\n{c}")).unwrap_or_default();
    rule_with(&format!("{own}  languages:\n{languages}{EXAMPLES}"))
}

#[test]
fn an_override_replaces_the_default_whole_and_takes_nothing_from_it() {
    let go = format!(
        "    go:\n      check:\n        type: command\n        command: [other, '{{{{ request.file.path }}}}']\n{}",
        "    rust: {}\n"
    );
    let catalog = loaded(rule_of(Some(COMMAND), &go)).unwrap();
    let rule = catalog.rule("p/a").unwrap();

    let CheckKind::Command(own) = &rule.check_in("go").unwrap().kind else {
        panic!("a command check is expected");
    };
    assert_eq!(own.program.command[0], "other");
    assert!(!own.program.independent, "`independent` is the default's");
    assert!(own.files.is_empty(), "`files` is the default's");
    let CheckKind::Command(default) = &rule.check_in("rust").unwrap().kind else {
        panic!("a command check is expected");
    };
    assert_eq!(default.program.command[0], "tool");
    assert!(default.program.independent);
    assert_eq!(rule.check_in("yaml"), rule.check.as_ref());
}

#[test]
fn a_language_the_rule_applies_to_needs_a_check_when_the_rule_has_none_of_its_own() {
    let one = format!(
        "    go:\n      check:\n{}    rust: {{}}\n",
        indented(COMMAND, 4)
    );

    rejected(rule_of(None, &one), "`languages.rust` has no `check`");
}

#[test]
fn a_rule_may_be_checked_by_its_languages_alone() {
    let both = format!(
        "    go:\n      check:\n{}    rust:\n      check:\n{}",
        indented(COMMAND, 4),
        indented(COMMAND, 4)
    );
    let catalog = loaded(rule_of(None, &both)).unwrap();
    let rule = catalog.rule("p/a").unwrap();

    assert!(rule.check.is_none());
    assert!(rule.check_in("go").is_some() && rule.check_in("rust").is_some());
    assert!(rule.check_in("yaml").is_none());
    assert!(rule.has_check());
}

#[test]
fn every_type_is_an_override_of_every_other() {
    let cel_over_command = format!("    go:\n      check:\n{}", indented(CEL, 4));
    let command_over_cel = format!("    go:\n      check:\n{}", indented(COMMAND, 4));
    let model = "    type: model\n    prompt: Is it?\n";
    let model_over_cel = format!("    go:\n      check:\n{}", indented(model, 4));

    let one = loaded(rule_of(Some(COMMAND), &cel_over_command)).unwrap();
    assert!(matches!(
        one.rule("p/a").unwrap().check_in("go").unwrap().kind,
        CheckKind::Cel(_)
    ));
    let two = loaded(rule_of(Some(CEL), &command_over_cel)).unwrap();
    assert!(matches!(
        two.rule("p/a").unwrap().check_in("go").unwrap().kind,
        CheckKind::Command(_)
    ));
    let three = loaded(rule_of(Some(CEL), &model_over_cel)).unwrap();
    assert!(matches!(
        three.rule("p/a").unwrap().check_in("go").unwrap().kind,
        CheckKind::Model(_)
    ));
}

#[test]
fn a_cel_override_selects_what_the_rule_is_about() {
    let wrong = "    type: cel\n    select: symbol\n    where: 'true'\n    message: m\n";
    let own = format!("    go:\n      check:\n{}", indented(wrong, 4));

    rejected(
        rule_of(Some(CEL), &own),
        "`select` is the rule's `scope.subject`",
    );
    let same = "    type: cel\n    select: file\n    where: 'false'\n    message: m\n";
    let own = format!("    go:\n      check:\n{}", indented(same, 4));
    assert!(loaded(rule_of(Some(CEL), &own)).is_ok());
}

#[test]
fn an_override_is_checked_as_a_block_of_its_type_is() {
    let broken = "    type: cel\n    select: file\n    where: 'object.nothing +'\n    message: m\n";
    let own = format!("    go:\n      check:\n{}", indented(broken, 4));
    rejected(rule_of(Some(COMMAND), &own), "`languages.go.check`");

    let no_program = "    type: command\n    command: []\n";
    let own = format!("    go:\n      check:\n{}", indented(no_program, 4));
    rejected(rule_of(Some(COMMAND), &own), "`command` needs a program");
}

#[test]
fn a_command_block_without_a_command_is_refused_at_the_rule_too() {
    rejected(
        rule_of(Some("    type: command\n"), "    go: {}\n"),
        "missing field `command`",
    );
}

#[test]
fn the_check_revision_of_a_language_follows_its_own_block_only() {
    let with = |program: &str| {
        let go = format!(
            "    go:\n      check:\n        type: command\n        command: [{program}, '{{{{ request.files }}}}']\n    rust: {{}}\n"
        );
        loaded(rule_of(Some(COMMAND), &go)).unwrap()
    };
    let (one, two) = (with("one"), with("two"));
    let revision =
        |catalog: &Catalog, language| catalog.rule("p/a").unwrap().check_revision(Some(language));

    assert_ne!(revision(&one, "go"), revision(&two, "go"));
    assert_eq!(revision(&one, "rust"), revision(&two, "rust"));
    assert_ne!(
        one.rule("p/a").unwrap().check_revision(None),
        two.rule("p/a").unwrap().check_revision(None),
        "without a language, every block counts"
    );
}

#[test]
fn the_meaning_does_not_follow_how_a_language_is_checked() {
    let with = |program: &str| {
        let go = format!(
            "    go:\n      check:\n        type: command\n        command: [{program}, '{{{{ request.files }}}}']\n"
        );
        loaded(rule_of(Some(COMMAND), &go)).unwrap()
    };

    assert_eq!(
        with("one").rule("p/a").unwrap().meaning_version(),
        with("two").rule("p/a").unwrap().meaning_version()
    );
}

const OWN_CEL_FIX: &str = "  check:
    type: cel
    select: file
    where: 'true'
    message: m
  fix:
    type: cel
    safety: safe
    edits: '[]'
";

/// A rule whose own fix is `OWN_CEL_FIX` and whose `go` fix has `block` after
/// its `type: cel`.
fn with_go_fix(block: &str) -> Files {
    rule_with(&format!(
        "{OWN_CEL_FIX}  languages:\n    go:\n      fix:\n        type: cel\n{block}{FIXED_EXAMPLES}"
    ))
}

#[test]
fn a_language_fix_replaces_the_rule_fix_and_keeps_the_type() {
    let catalog = loaded(with_go_fix(
        "        safety: safe\n        edits: '[remove(request.finding.span)]'\n",
    ))
    .unwrap();
    let rule = catalog.rule("p/a").unwrap();

    let edits = |language| match &rule.fix_in(language).unwrap().kind {
        FixKind::Cel(fix) => fix.edits.clone(),
        other => panic!("a cel fix is expected: {other:?}"),
    };
    assert_eq!(edits("go"), "[remove(request.finding.span)]");
    assert_eq!(edits("rust"), "[]");
}

#[test]
fn the_fixes_of_a_rule_agree_on_safety_priority_and_scope() {
    for (block, setting) in [
        ("        safety: unsafe\n        edits: '[]'\n", "safety"),
        (
            "        safety: safe\n        priority: -5\n        edits: '[]'\n",
            "priority",
        ),
        (
            "        safety: safe\n        scope: files\n        edits: '[]'\n",
            "scope",
        ),
    ] {
        let err = loaded(with_go_fix(block)).unwrap_err();
        assert!(
            err.contains("agree on `safety`, `priority` and `scope`"),
            "{setting}: {err}"
        );
    }
}

#[test]
fn a_rule_with_a_command_in_any_language_is_in_the_recommended_project() {
    let model = "      check:\n        type: model\n        prompt: Is it?\n";
    let command = format!("      check:\n{}", indented(COMMAND, 4));
    let languages = format!("    go:\n{model}    rust:\n{command}");
    let catalog = loaded(rule_of(None, &languages)).unwrap();

    let rules = lighthouse_spec::Config::parse_inline("extends = [\"p/recommended\"]")
        .unwrap()
        .resolve(std::path::Path::new("a.rs"), "rust", catalog.projects())
        .unwrap();

    assert!(
        rules.contains_key("p/a"),
        "{:?}",
        rules.keys().collect::<Vec<_>>()
    );
}

#[test]
fn a_fixed_example_needs_a_fix_for_its_own_language() {
    let examples = "  examples:
    - name: bad
      language: rust
      kind: invalid
      files: [{ path: a.rs, body: x }]
      expect: [{ line: 1 }]
      fixed: [{ path: a.rs, body: y }]
    - name: good
      language: rust
      kind: valid
      files: [{ path: a.rs, body: y }]
";
    let files = rule_with(&format!(
        "  check:\n{CEL}  languages:\n    go:\n      fix:\n        type: cel\n        safety: safe\n        edits: '[remove(request.finding.span)]'\n    rust: {{}}\n{examples}"
    ));

    rejected(files, "needs an invalid example with `fixed`");
}

#[test]
fn fix_scopes_are_compared_as_they_resolve_not_as_they_are_declared() {
    // The own fix declares none, which is `references`.
    let same = with_go_fix(
        "        safety: safe\n        scope: references\n        edits: '[remove(request.finding.span)]'\n",
    );
    loaded(same).unwrap();

    let narrower = with_go_fix(
        "        safety: safe\n        scope: file\n        edits: '[remove(request.finding.span)]'\n",
    );
    rejected(narrower, "agree on");
}

#[test]
fn the_prompt_of_a_model_check_a_language_gives_is_the_prompt_of_the_rule_told_to_models() {
    let model = "      check:\n        type: model\n        prompt: Is it a note?\n";
    let catalog = loaded(rule_of(None, &format!("    go:\n{model}"))).unwrap();

    let told = catalog.rule("p/a").unwrap().reference_in("go");

    assert_eq!(told.prompt, "Is it a note?");
}

#[test]
fn a_model_is_told_the_prompt_and_the_examples_of_the_language_of_the_subject() {
    let model = "      check:\n        type: model\n        prompt: Is it a note?\n";
    let more = "    - name: rusty\n      language: rust\n      kind: invalid\n      files: [{ path: a.rs, body: z }]\n      expect: [{ line: 1 }]\n";
    let files = rule_with(&format!(
        "  check:\n{CEL}  languages:\n    go:\n{model}{EXAMPLES}{more}"
    ));
    let catalog = loaded(files).unwrap();
    let rule = catalog.rule("p/a").unwrap();

    let (go, rust) = (rule.reference_in("go"), rule.reference_in("rust"));

    assert_eq!(go.prompt, "Is it a note?");
    assert_eq!(rust.prompt, rule.requirement);
    assert!(
        go.invalid
            .iter()
            .chain(&go.valid)
            .all(|s| s.language == "go")
    );
    assert_eq!(rust.invalid.len(), 1);
    assert!(rust.valid.is_empty());
    assert_eq!(
        rule.references().keys().collect::<Vec<_>>(),
        ["", "go", "rust"]
    );
}
