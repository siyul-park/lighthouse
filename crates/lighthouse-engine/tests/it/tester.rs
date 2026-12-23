use std::time::Duration;

use lighthouse_engine::{ExampleRun, ModelOptions, RuleTester, Spent};
use lighthouse_model::{
    Diagnostic, Fingerprint, Options, Position, Safety, Severity, Span,
    ucm::{Capability, EditOp, FixOutcome, Fragment},
};
use lighthouse_model::{RunScope, ucm::Applicability};
use lighthouse_plugin::{
    Context, Error, FixRequest, Fixer, FixerManifest, Fragments, Indexed, LanguageManifest,
    LanguageProvider, Plugin, PluginManifest, Registry, Rule, RuleManifest, Unit, Workspace,
};
use lighthouse_spec::Catalog;

struct Notes(LanguageManifest);

impl LanguageProvider for Notes {
    fn manifest(&self) -> &LanguageManifest {
        &self.0
    }
    fn index(&self, _: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, Error> {
        Ok(Indexed {
            units: units
                .iter()
                .map(|unit| {
                    Fragments::new(
                        unit.id,
                        unit.files
                            .iter()
                            .map(|s| Fragment {
                                files: vec![s.file.clone()],
                                ..Fragment::default()
                            })
                            .collect(),
                    )
                })
                .collect(),
            ..Indexed::default()
        })
    }
}

/// Flags every line containing the configured word (default `TODO`).
struct Marker {
    meta: RuleManifest,
    word: &'static str,
}

impl Rule for Marker {
    fn manifest(&self) -> &RuleManifest {
        &self.meta
    }

    fn validate(&self, options: &Options) -> Result<(), Error> {
        match options.keys().find(|k| *k != "word") {
            Some(key) => Err(Error::Options {
                rule: self.meta.id.clone(),
                message: format!("unknown option `{key}`"),
            }),
            None => Ok(()),
        }
    }

    fn check(&self, ctx: &Context, options: &Options) -> Result<Vec<Diagnostic>, Error> {
        let (file, text) = ctx
            .file
            .ok_or_else(|| Error::Failed("no file".to_owned()))?;
        let word = options
            .get("word")
            .and_then(|w| w.as_str())
            .unwrap_or(self.word);
        let found = text
            .get()
            .lines()
            .enumerate()
            .filter(|(_, l)| l.contains(word));
        Ok(found
            .map(|(i, _)| {
                let at = Position {
                    line: u32::try_from(i + 1).unwrap(),
                    col: 1,
                };
                Diagnostic::new(
                    &self.meta.id,
                    self.meta.severity,
                    format!("found {word}"),
                    &file.path,
                    Span { start: at, end: at },
                    Fingerprint::new(&self.meta.id, &file.path.to_string_lossy(), ""),
                )
            })
            .collect())
    }
}

/// Rewrites the flagged line, `TODO` into `DONE`.
struct Done(FixerManifest);

impl Fixer for Done {
    fn manifest(&self) -> &FixerManifest {
        &self.0
    }

    fn fix(&self, request: &FixRequest) -> Result<FixOutcome, Error> {
        let line = request.finding.span.start.line;
        let text = request
            .text
            .lines()
            .nth(line as usize - 1)
            .unwrap_or_default();
        let at = |col: usize| Position {
            line,
            col: u32::try_from(col + 1).unwrap(),
        };
        Ok(FixOutcome::Proposed {
            description: "done".to_owned(),
            ops: vec![EditOp::Replace {
                file: request.finding.file.clone(),
                span: Span {
                    start: at(0),
                    end: at(text.len()),
                },
                // A line that says so is fixed into another rule's word.
                text: text.replace(
                    "TODO",
                    if text.contains("(wip)") {
                        "WIP"
                    } else {
                        "DONE"
                    },
                ),
            }],
            safety: Safety::Safe,
        })
    }
}

struct Fake(PluginManifest);

impl Plugin for Fake {
    fn manifest(&self) -> &PluginManifest {
        &self.0
    }

    fn languages(&self) -> Vec<Box<dyn LanguageProvider>> {
        vec![Box::new(Notes(LanguageManifest {
            capabilities: vec![Capability::Overlays],
            ..LanguageManifest::new("notices", vec!["**/*.txt".to_owned()])
        }))]
    }

    fn fixers(&self) -> Vec<Box<dyn Fixer>> {
        vec![Box::new(Done(FixerManifest {
            id: "fake/marker".to_owned(),
            requires: Vec::new(),
        }))]
    }

    fn rules(&self) -> Vec<Box<dyn Rule>> {
        let marker = |id: &str, word| -> Box<dyn Rule> {
            Box::new(Marker {
                meta: RuleManifest {
                    id: id.to_owned(),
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
                word,
            })
        };
        vec![marker("fake/marker", "TODO"), marker("fake/wip", "WIP")]
    }
}

fn registry() -> Registry {
    let mut registry = Registry::default();
    registry
        .register(&Fake(PluginManifest {
            id: "fake".to_owned(),
            version: "0".to_owned(),
        }))
        .unwrap();
    registry
}

fn catalog(examples: &str) -> Catalog {
    catalog_with("", examples)
}

/// `text` one level deeper, as it sits under `spec:`.
fn under_spec(text: &str) -> String {
    text.lines().map(|l| format!("  {l}\n")).collect()
}

fn catalog_with(fix: &str, examples: &str) -> Catalog {
    Catalog::from_files(marker_files(fix, examples), &lighthouse_test_support::cel()).unwrap()
}

/// The pack `fake` with the rule `marker`.
fn marker_files(fix: &str, examples: &str) -> lighthouse_spec::Files {
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: fake/marker
spec:
  title: Marker
  context: Words are flagged.
  scope: {{ subject: file }}
  requirement: A file MUST NOT contain the marker word.
  severity: warn
  params:
    properties:
      word:
        type: string
        default: TODO
        description: Word to flag.
    additionalProperties: false
  check:
    type: cel
    select: file
    where: 'true'
    message: m
{}  examples:
{}",
        under_spec(fix),
        under_spec(examples)
    );
    let pack = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: fake\nspec:\n  title: Fake\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [marker]\n";
    [
        ("fake/pack.yaml", pack),
        ("fake/s/marker.yaml", rule.as_str()),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .collect()
}

const HOLDING: &str = "  - name: flagged
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: |-
          fine
          TODO later
    expect:
      - line: 2
        message: found TODO
  - name: clean
    language: notices
    kind: valid
    files:
      - path: a.txt
        body: fine
  - name: custom-word
    language: notices
    kind: invalid
    params:
      word: FIXME
    files:
      - path: docs/notices.txt
        body: |-
          TODO is fine here
          FIXME is not
      - path: other.txt
        body: FIXME too
    expect:
      - line: 2
        path: docs/notices.txt
      - line: 1
        path: other.txt
";

#[test]
fn holding_examples_pass_through_the_engine() {
    let catalog = catalog(HOLDING);
    let failures = RuleTester::new(registry, &catalog).check_all();
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn broken_examples_report_the_rule_example_and_reason() {
    let catalog = catalog(
        "  - name: wrong-line
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: |-
          fine
          TODO later
    expect:
      - line: 1
  - name: unexpected
    language: notices
    kind: valid
    files:
      - path: a.txt
        body: TODO
  - name: wrong-message
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: TODO
    expect:
      - line: 1
        message: nope
  - name: silent
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: clean
    expect:
      - line: 1
",
    );
    let failures = RuleTester::new(registry, &catalog).check_all();
    assert_eq!(failures.len(), 4, "{failures:?}");
    assert!(failures[0].starts_with(
        "fake/marker wrong-line: expected diagnostics at lines [1], got [2: found TODO]"
    ));
    assert!(
        failures[1]
            .starts_with("fake/marker unexpected: expected no diagnostics, got [1: found TODO]")
    );
    assert!(failures[2].contains("wrong-message: line 1: `found TODO` lacks `nope`"));
    assert!(failures[3].contains("silent: expected diagnostics at lines [1], got none"));
}

#[test]
fn engine_errors_in_an_example_are_failures_not_panics() {
    let catalog = catalog(HOLDING);
    let failures = RuleTester::new(Registry::default, &catalog).check_all();
    assert_eq!(failures.len(), 3, "{failures:?}");
    assert!(
        failures[0].starts_with("fake/marker flagged: "),
        "{failures:?}"
    );
}

#[test]
fn rule_tester_plugin_env() {
    let catalog = catalog(HOLDING);
    let rule = catalog.rule("fake/marker").unwrap();

    let failures = RuleTester::new(registry, &catalog)
        .plugin_env(vec![("PLUGIN_VARIABLE".to_owned(), "1".to_owned())])
        .tested(rule)
        .failures;

    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn rule_tester_version_files() {
    let catalog = catalog(HOLDING);
    let rule = catalog.rule("fake/marker").unwrap();
    // The rule flags the file the example is given, which only a version file
    // the tester copies in can be.
    let files = std::collections::BTreeMap::from([("v.txt".to_owned(), "TODO\n".to_owned())]);

    let given = RuleTester::new(registry, &catalog)
        .version_files(files)
        .tested(rule)
        .failures;
    let bare = RuleTester::new(registry, &catalog).tested(rule).failures;

    assert!(
        given.iter().any(|f| f.starts_with("fake/marker clean")),
        "{given:?}"
    );
    assert!(bare.is_empty(), "{bare:?}");
}

#[test]
fn rule_tester_tested() {
    let catalog = catalog(HOLDING);
    let rule = catalog.rule("fake/marker").unwrap();
    assert!(
        RuleTester::new(registry, &catalog)
            .tested(rule)
            .failures
            .is_empty()
    );
    let failures = RuleTester::new(registry, &catalog)
        .language("go")
        .tested(rule)
        .failures;
    assert_eq!(failures, ["fake/marker: no example for language `go`"]);
}

#[test]
fn rule_tester_planting_runs_an_example_with_the_registry_and_catalog_it_plants() {
    let planting = "  - name: planted
    language: notices
    kind: valid
    files:
      - path: a.txt
        body: fine
      - path: rules/mine.yaml
        body: |-
          apiVersion: lighthouse/v1alpha1
          kind: Rule
          metadata:
            name: local/mine
";
    let catalog = catalog(&format!("{HOLDING}{planting}"));
    let rule = catalog.rule("fake/marker").unwrap();
    let plant: lighthouse_engine::Plant<'_> = Box::new(|files| {
        assert_eq!(files.keys().collect::<Vec<_>>(), ["mine.yaml"]);
        Ok(lighthouse_engine::Planted {
            registry: registry(),
            catalog: catalog.clone(),
        })
    });
    let bare = RuleTester::new(Registry::default, &catalog);
    let planting = RuleTester::new(Registry::default, &catalog)
        .planting(plant, std::sync::Arc::new(|_| false));

    let planted = |tester: &RuleTester<'_>| {
        tester
            .tested(rule)
            .failures
            .iter()
            .any(|failure| failure.contains("planted"))
    };
    assert!(planted(&bare));
    assert!(!planted(&planting));
}

const MISSING_TOOL: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: fake/tool
spec:
  title: Tool
  context: A program judges the file.
  scope: { subject: file }
  requirement: A file MUST satisfy the tool.
  severity: warn
  languages:
    notices:
      check:
        type: command
        files: [\"**/*.txt\"]
        command: [lighthouse-no-such-tool, \"{{ request.file.path }}\"]
        output: status
  examples:
    - name: bad
      language: notices
      kind: invalid
      files: [{ path: a.txt, body: bad }]
      expect: [{ line: 1 }]
    - name: good
      language: notices
      kind: valid
      files: [{ path: a.txt, body: good }]
";

/// A catalog whose only rule is the command check `tool`.
fn tool_catalog(tool: &str) -> Catalog {
    let pack = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: fake\nspec:\n  title: Fake\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [tool]\n";
    Catalog::from_files(
        [("fake/pack.yaml", pack), ("fake/s/tool.yaml", tool)]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
        &lighthouse_test_support::cel(),
    )
    .unwrap()
}

#[test]
fn rule_tester_skipped() {
    let catalog = tool_catalog(MISSING_TOOL);
    let tester = RuleTester::new(registry, &catalog);

    let failures = tester.check_all();
    let skipped = tester.tested(catalog.rule("fake/tool").unwrap()).skipped;

    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(
        skipped,
        [
            "fake/tool bad: `lighthouse-no-such-tool` is not installed",
            "fake/tool good: `lighthouse-no-such-tool` is not installed"
        ]
    );
}

#[test]
fn a_rule_has_nothing_to_show_in_a_language_it_does_not_apply_to() {
    let catalog = catalog_with("languages:\n  notices: {}\n", HOLDING);
    let rule = catalog.rule("fake/marker").unwrap();
    let tester = || RuleTester::new(registry, &catalog);

    assert!(tester().language("go").tested(rule).failures.is_empty());
    assert!(!tester().language("go").applies(rule));
    assert!(tester().language("notices").applies(rule));
    assert!(
        tester()
            .language("notices")
            .tested(rule)
            .failures
            .is_empty()
    );
}

const FIX: &str = "fix:
  safety: unsafe
  type: cel
  edits: '[remove(request.finding.span)]'
";

fn fixing(fixed: &str, again: &str) -> Catalog {
    catalog_with(
        FIX,
        &format!(
            "  - name: todo
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: |-
          fine
          TODO later
    expect:
      - line: 2
    fixed:
      - path: a.txt
        body: |-
{fixed}
  - name: ok
    language: notices
    kind: valid
    files:
      - path: a.txt
        body: |-
{again}
"
        ),
    )
}

#[test]
fn a_fix_example_passes_when_the_fix_gives_its_fixed_text_and_the_rule_stops_firing() {
    let catalog = fixing("          fine\n          DONE later", "          fine");

    let failures = RuleTester::new(registry, &catalog).check_all();

    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn a_fix_example_fails_when_the_fixed_text_differs() {
    let catalog = fixing("          fine\n          TODO later", "          fine");

    let failures = RuleTester::new(registry, &catalog).check_all();

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("todo: fix of `a.txt` is not what `fixed` says"),
        "{failures:?}"
    );
    assert!(failures[0].contains("+DONE later"));
}

#[test]
fn a_fix_example_fails_when_the_fixer_applies_nothing() {
    let catalog = fixing("          fine\n          DONE later", "          fine");

    let failures = RuleTester::new(Registry::default, &catalog).check_all();

    assert!(
        failures
            .iter()
            .any(|f| f.contains("fix applied nothing") || f.contains("unknown rule")),
        "{failures:?}"
    );
}

#[test]
fn example_run_checks_an_example_with_the_given_configuration() {
    let catalog = catalog(HOLDING);
    let rule = catalog.rules().next().unwrap();
    let config = lighthouse_spec::Config::parse_inline(
        "plugins = [\"fake\"]\n[rules.\"fake/marker\"]\nlevel = \"warn\"\n",
    )
    .unwrap();
    let run = ExampleRun {
        registry: registry(),
        config,
        catalog: &catalog,
        models: ModelOptions::default(),
        version_files: Default::default(),
        search: None,
    };

    let outcome = run.run("fake/marker", &rule.examples[0]).unwrap();

    assert_eq!(outcome.diagnostics.len(), 1);
    assert_eq!(outcome.diagnostics[0].span.start.line, 2);
}

/// Two rules that flag a word: `fake/marker` (`TODO`) with the examples
/// `marker`, and `fake/wip` (`WIP`) with the examples `wip`.
fn pair(marker: &str, wip: &str, fix: &str) -> Catalog {
    let rule = |name: &str, word: &str, fix: &str, examples: &str| {
        format!(
            "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: fake/{name}
spec:
  title: {name}
  context: Words are flagged.
  scope: {{ subject: file }}
  requirement: A file MUST NOT contain the word.
  severity: warn
  params:
    properties:
      word:
        type: string
        default: {word}
        description: Word to flag.
    additionalProperties: false
  check:
    type: cel
    select: file
    where: 'true'
    message: m
{}  examples:
{}",
            under_spec(fix),
            under_spec(examples)
        )
    };
    let pack = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: fake\nspec:\n  title: Fake\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [marker, wip]\n";
    let marker = rule("marker", "TODO", fix, marker);
    let wip = rule("wip", "WIP", "", wip);
    Catalog::from_files(
        [
            ("fake/pack.yaml", pack),
            ("fake/s/marker.yaml", marker.as_str()),
            ("fake/s/wip.yaml", wip.as_str()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect(),
        &lighthouse_test_support::cel(),
    )
    .unwrap()
}

const WIP_CLEAN: &str = "  - name: clean
    language: notices
    kind: valid
    files:
      - path: a.txt
        body: fine
";

const WIP_INVALID: &str = "  - name: flagged
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: WIP
    expect:
      - line: 1
";

fn marker_valid(body: &str, conflicts: &str) -> String {
    format!(
        "  - name: clean
    language: notices
    kind: valid
{conflicts}    files:
      - path: a.txt
        body: |-
{}
",
        body.lines()
            .map(|l| format!("          {l}\n"))
            .collect::<String>()
            .trim_end()
    ) + WIP_INVALID_FOR_MARKER
}

const WIP_INVALID_FOR_MARKER: &str = "  - name: flagged
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: TODO
    expect:
      - line: 1
";

fn failures_of(catalog: &Catalog) -> Vec<String> {
    RuleTester::new(registry, catalog).check_all()
}

#[test]
fn a_valid_example_that_breaks_another_rule_is_a_failure() {
    let catalog = pair(
        &marker_valid("fine\nWIP here", ""),
        &(WIP_CLEAN.to_owned() + WIP_INVALID),
        "",
    );

    let failures = failures_of(&catalog);

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].starts_with("fake/marker clean: it also breaks fake/wip"),
        "{failures:?}"
    );
}

#[test]
fn a_declared_conflict_is_reported_and_not_a_failure() {
    let catalog = pair(
        &marker_valid("fine\nWIP here", "    conflicts: [fake/wip]\n"),
        &(WIP_CLEAN.to_owned() + WIP_INVALID),
        "",
    );
    let tester = RuleTester::new(registry, &catalog);

    let tested = tester.tested(catalog.rule("fake/marker").unwrap());

    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    assert_eq!(tested.conflicts.len(), 1, "{:?}", tested.conflicts);
    assert!(
        tested.conflicts[0]
            .line()
            .starts_with("fake/marker clean: it also breaks fake/wip")
    );
}

#[test]
fn a_declared_conflict_that_no_longer_fires_is_a_failure() {
    let catalog = pair(
        &marker_valid("fine", "    conflicts: [fake/wip]\n"),
        &(WIP_CLEAN.to_owned() + WIP_INVALID),
        "",
    );

    let failures = failures_of(&catalog);

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("declares a conflict with fake/wip"),
        "{failures:?}"
    );
}

fn fixing_pair(before: &str, after: &str) -> Catalog {
    let (before, after) = (
        before.replace('\n', "\n          "),
        after.replace('\n', "\n          "),
    );
    let fix_example = format!(
        "  - name: todo
    language: notices
    kind: invalid
    files:
      - path: a.txt
        body: |-
          {before}
    expect:
      - line: 1
    fixed:
      - path: a.txt
        body: |-
          {after}
  - name: clean
    language: notices
    kind: valid
    files:
      - path: a.txt
        body: fine
"
    );
    pair(&fix_example, &(WIP_CLEAN.to_owned() + WIP_INVALID), FIX)
}

#[test]
fn a_fix_that_introduces_a_finding_of_another_rule_is_a_failure() {
    let catalog = fixing_pair("TODO (wip)", "WIP (wip)");

    let failures = failures_of(&catalog);

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("todo: its fix introduces fake/wip"),
        "{failures:?}"
    );
}

#[test]
fn a_finding_the_example_had_before_its_fix_is_not_introduced_by_it() {
    let catalog = fixing_pair("TODO\nWIP", "DONE\nWIP");

    let failures = failures_of(&catalog);

    assert_eq!(failures.len(), 1, "{failures:?}");
    assert!(
        failures[0].contains("todo: it also breaks fake/wip"),
        "{failures:?}"
    );
}

#[test]
fn spent_sums_by_phase() {
    let one = Spent {
        check: Duration::from_millis(3),
        fix: Duration::from_millis(2),
        crossing: Duration::from_millis(1),
    };
    let two = one + one;
    assert_eq!(two.check, Duration::from_millis(6));
    assert_eq!(two.total(), Duration::from_millis(12));
}

/// The command check `tool` over a program that is installed.
fn installed_tool() -> String {
    MISSING_TOOL.replace("lighthouse-no-such-tool", "sh")
}

#[test]
fn rule_tester_runs_the_command_of_a_project_without_any_trust_step() {
    let catalog = tool_catalog(&installed_tool());
    let rule = catalog.rule("fake/tool").unwrap();
    let tester = RuleTester::new(registry, &catalog);

    assert!(tester.tested(rule).skipped.is_empty());
}

/// A shareable project that says `notices` is written by injection and needs
/// the plugin `needs`.
fn authoring(needs: &str) -> Catalog {
    let project = format!(
        "apiVersion: lighthouse/v1alpha1
kind: Project
metadata:
  name: fake/authoring
spec:
  plugins: [{needs}]
  injections:
    - id: notices
      files: ['**/*.md']
      select: '$.text'
      language: notices
"
    );
    let mut files = marker_files("", HOLDING);
    files.insert("fake/authoring.yaml".to_owned(), project);
    Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap()
}

#[test]
fn rule_tester_lacking_plugins_counts_the_examples_that_need_one_the_registry_lacks() {
    let catalog = authoring("lang-absent");
    let rule = catalog.rule("fake/marker").unwrap();
    let tester = RuleTester::new(registry, &catalog);

    let lacking = tester.tested(rule).lacking;
    let failures = tester.check_all();

    assert_eq!(lacking.len(), 1);
    assert_eq!(lacking["lang-absent"], 3, "{lacking:?}");
    assert!(failures.is_empty(), "skipped, not failed: {failures:?}");
}

#[test]
fn rule_tester_lacks_nothing_when_the_plugins_an_example_needs_are_there() {
    let catalog = authoring("fake");
    let rule = catalog.rule("fake/marker").unwrap();
    let tester = RuleTester::new(registry, &catalog);

    assert!(tester.tested(rule).lacking.is_empty());
    assert!(tester.check_all().is_empty());
}

#[test]
fn examples_in_a_language_an_attribute_has_no_value_for_are_not_applicable() {
    let mut files = marker_files("", HOLDING);
    let rule = files.get_mut("fake/s/marker.yaml").unwrap();
    *rule = rule.replace("where: 'true'", "where: 'request.file.size > 0'");
    let attribute = "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: fake/size\nspec:\n  subject: file\n  field: size\n  description: How long a file is.\n  languages:\n    rust:\n      value:\n        type: cel\n        expression: 'request.file.path.size()'\n";
    files.insert("fake/size.yaml".to_owned(), attribute.to_owned());
    let catalog = Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap();
    let tester = RuleTester::new(registry, &catalog);
    let rule = catalog.rule("fake/marker").unwrap();

    let tested = tester.tested(rule);
    let skipped = tested.skipped.clone();
    let not_applicable = tester.not_applicable(rule);

    assert!(tested.failures.is_empty(), "{:?}", tested.failures);
    assert!(skipped.is_empty(), "{skipped:?}");
    assert_eq!(not_applicable.len(), 3, "{not_applicable:?}");
    assert!(
        not_applicable[0].contains("fake/size") && not_applicable[0].contains("notices"),
        "{not_applicable:?}"
    );
}

/// The marker rule reading `fake/twice`, which reads `fake/size` (a rust
/// block only) unless `twice_notes` gives it a block for `notices`.
fn twice_of_size(twice_notes: &str) -> Catalog {
    let mut files = marker_files("", HOLDING);
    let rule = files.get_mut("fake/s/marker.yaml").unwrap();
    *rule = rule.replace("where: 'true'", "where: 'request.file.twice > 0'");
    let header = |name: &str, field: &str| {
        format!(
            "apiVersion: lighthouse/v1alpha1\nkind: Attribute\nmetadata:\n  name: fake/{name}\nspec:\n  subject: file\n  field: {field}\n  description: d\n"
        )
    };
    let size = format!(
        "{}  languages:\n    rust:\n      value:\n        type: cel\n        expression: '1'\n",
        header("size", "size")
    );
    let twice = format!(
        "{}  value:\n    type: cel\n    expression: 'request.file.size * 2'\n{twice_notes}",
        header("twice", "twice")
    );
    files.insert("fake/size.yaml".to_owned(), size);
    files.insert("fake/twice.yaml".to_owned(), twice);
    Catalog::from_files(files, &lighthouse_test_support::cel()).unwrap()
}

#[test]
fn rule_tester_not_applicable_follows_the_block_of_the_example_language() {
    let notices =
        "  languages:\n    notices:\n      value:\n        type: cel\n        expression: '4'\n";
    let (reading, own) = (twice_of_size(""), twice_of_size(notices));
    let applicable = |catalog: &Catalog| {
        let tester = RuleTester::new(registry, catalog);
        let rule = catalog.rule("fake/marker").unwrap();
        (
            tester.not_applicable(rule).len(),
            tester.tested(rule).failures,
        )
    };

    let (absent, _) = applicable(&reading);
    let (none, failures) = applicable(&own);

    assert_eq!(absent, 3, "a control: the default block reads `fake/size`");
    assert_eq!(none, 0);
    assert!(failures.is_empty(), "{failures:?}");
}

/// A rule whose `markdown` block flags every file and whose `rust` block
/// flags none, with an example of each language that holds only under its
/// own block.
const BLOCKS: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/blocks
spec:
  title: Blocks
  context: Each language is checked by its own block.
  scope: { subject: file }
  requirement: A markdown file MUST NOT exist.
  severity: warn
  languages:
    markdown:
      check:
        type: cel
        select: file
        where: 'true'
        message: flagged
    rust:
      check:
        type: cel
        select: file
        where: 'false'
        message: never
  examples:
    - name: markdown-is-flagged
      language: markdown
      kind: invalid
      files:
        - path: a.md
          body: text
      expect:
        - line: 1
    - name: rust-is-not
      language: rust
      kind: valid
      files:
        - path: a.rs
          body: fn a() {}
";

fn blocks_files(rule: &str) -> lighthouse_spec::Files {
    let pack = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: demo\nspec:\n  title: Demo\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [blocks]\n";
    [("demo/pack.yaml", pack), ("demo/s/blocks.yaml", rule)]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

/// The failures of the examples of `rule`, a variant of [`BLOCKS`].
fn failures_of_blocks(rule: &str) -> Vec<String> {
    failures_of_files(blocks_files(rule))
}

/// The failures of the examples of the rules of `files`, over the rust and
/// markdown plugins.
fn failures_of_files(files: lighthouse_spec::Files) -> Vec<String> {
    let catalog = Catalog::from_files(files.clone(), &lighthouse_test_support::cel()).unwrap();
    let config = lighthouse_spec::Config::parse_inline(&format!(
        "plugins = [{{ id = \"lang-rust\", path = {:?} }}, {{ id = \"lang-markdown\", path = {:?} }}]",
        lighthouse_test_support::lang_rust().to_str().unwrap(),
        lighthouse_test_support::lang_markdown().to_str().unwrap(),
    ))
    .unwrap();
    let registry = lighthouse_test_support::pooled(
        || lighthouse_test_support::with_packs(files.clone()),
        &config,
    );
    RuleTester::new(&registry, &catalog).check_all()
}

#[test]
fn the_examples_of_a_language_pass_under_the_block_of_that_language_only() {
    let swapped = BLOCKS
        .replace("where: 'true'", "where: 'x'")
        .replace("where: 'false'", "where: 'true'")
        .replace("where: 'x'", "where: 'false'");

    assert!(failures_of_blocks(BLOCKS).is_empty());
    assert_eq!(failures_of_blocks(&swapped).len(), 2);
}

/// A rule about symbols: its own block reads `name`, and its `rust` block
/// reads `kind`, which the attributes of the symbols hold only for a rule that
/// reads them.
const READS: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/blocks
spec:
  title: Blocks
  context: Each language is checked by its own block.
  scope: { subject: symbol }
  requirement: A function MUST NOT take parameters.
  severity: warn
  check:
    type: cel
    select: symbol
    where: 'object.name == \"main\"'
    message: m
  languages:
    markdown: {}
    rust:
      check:
        type: cel
        select: symbol
        where: 'size(object.params) > 0'
        message: has parameters
  examples:
    - name: rust-reads-its-params
      language: rust
      kind: invalid
      files:
        - path: src/lib.rs
          body: 'fn a(x: i32) {}'
      expect:
        - line: 1
    - name: no-function
      language: rust
      kind: valid
      files:
        - path: src/lib.rs
          body: 'fn a() {}'
";

#[test]
fn a_block_reads_the_attributes_of_its_own_language_whatever_another_block_reads() {
    let failures = failures_of_blocks(READS);
    assert!(failures.is_empty(), "{failures:?}");
}

/// A rule whose own fix reads `custom`, which only `markdown` has a value
/// for, and whose `rust` language replaces the fix alone.
const FIX_ONLY: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/blocks
spec:
  title: Blocks
  context: A fix-only override keeps the check of the rule.
  scope: { subject: symbol }
  requirement: A file MUST NOT exist.
  severity: error
  check:
    type: cel
    select: symbol
    where: 'object.kind == \"function\"'
    message: flagged
  fix:
    safety: unsafe
    type: cel
    edits: 'request.file.custom > 0 ? [remove(request.finding.span)] : []'
  languages:
    markdown: {}
    rust:
      fix:
        safety: unsafe
        type: cel
        edits: '[remove(request.finding.span)]'
  examples:
    - name: rust-is-flagged-and-fixed
      language: rust
      kind: invalid
      files:
        - path: src/lib.rs
          body: 'fn a() {}'
      expect:
        - line: 1
      fixed:
        - path: src/lib.rs
          body: ''
    - name: no-function-is-clean
      language: rust
      kind: valid
      files:
        - path: src/lib.rs
          body: 'const A: i32 = 1;'
";

const CUSTOM: &str = "apiVersion: lighthouse/v1alpha1
kind: Attribute
metadata:
  name: demo/custom
spec:
  subject: file
  field: custom
  description: d
  languages:
    markdown:
      value:
        type: cel
        expression: '1'
";

#[test]
fn a_language_that_replaces_only_the_fix_keeps_the_check_without_the_attributes_of_the_fix_it_left()
{
    let mut files = blocks_files(FIX_ONLY);
    files.insert("demo/custom.yaml".to_owned(), CUSTOM.to_owned());

    let failures = failures_of_files(files);

    assert!(failures.is_empty(), "{failures:?}");
}

/// A rule whose own check only a model can make, and whose `markdown` block
/// flags every file: a `text` example of a Markdown file is judged by the
/// block of its file, not by the own check of the rule.
const MODEL_AND_BLOCK: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/blocks
spec:
  title: Blocks
  context: Each language is checked by its own block.
  scope: { subject: file }
  requirement: A markdown file MUST NOT exist.
  severity: warn
  check:
    type: cel
    select: file
    where: 'false'
    abstain: 'true'
    message: asked
  languages:
    markdown:
      check:
        type: cel
        select: file
        where: 'true'
        message: flagged
  examples:
    - name: a-file-of-another-language
      language: text
      kind: invalid
      files:
        - path: a.md
          body: text
      expect:
        - line: LINE
    - name: rust-is-not
      language: text
      kind: valid
      files:
        - path: a.rs
          body: fn a() {}
";

#[test]
fn a_neutral_example_is_skipped_only_when_the_check_of_every_file_is_made_by_a_model() {
    let held = MODEL_AND_BLOCK.replace("LINE", "1");
    let wrong = MODEL_AND_BLOCK.replace("LINE", "9");

    assert!(failures_of_blocks(&held).is_empty());
    let failed = failures_of_blocks(&wrong);
    assert_eq!(failed.len(), 1, "{failed:?}");
}
