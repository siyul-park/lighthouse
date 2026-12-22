use std::{fs, path::PathBuf};

use lighthouse_report::docs::{
    AttributeDoc, Context, FunctionDoc, OPERATIONS, ProjectRules, RuleDoc, State,
    fix_operations_markdown, help_path, pages, render_rule, rule_markdown,
};
use lighthouse_spec::Catalog;
use lighthouse_test_support::catalog::{files, pack, rule};

const ALPHA: &str = "  title: Alpha holds
  context: Keeps alpha true.
  scope: { subject: symbol }
  requirement: Alpha MUST hold.
  severity: error
  check:
    type: cel
    select: symbol
    where: 'true'
    message: m
  params:
    properties:
      limit:
        type: integer
        default: 3
        description: How many.
    additionalProperties: false
  languages:
    go:
      params: { limit: 5 }
  examples:
    - name: broken
      language: go
      kind: invalid
      params: { limit: 1 }
      files:
        - { path: a.go, body: 'broken()' }
        - { path: b.go, body: 'also()' }
      expect: [{ line: 1, path: a.go }]
    - name: fine
      language: go
      kind: valid
      files: [{ path: a.go, body: 'fine()' }]
  provenance:
    wasDerivedFrom: [Someone 2001]
";

const BETA: &str = "  title: Beta is advice
  context: Advises beta.
  scope: { subject: project }
  requirement: Beta SHOULD be considered.
";

const MODULE: &str = "  title: Module holds
  context: Keeps the module.
  scope: { subject: file }
  requirement: The module MUST hold.
  severity: error
  check:
    type: cel
    select: file
    where: 'true'
    message: m
  examples:
    - name: broken
      language: go
      kind: invalid
      files:
        - { path: go.mod, body: 'module example.com/m' }
        - { path: Cargo.toml, body: '[package]' }
        - { path: rule.yaml, body: 'kind: Rule' }
        - { path: a.go, body: 'broken()' }
      expect: [{ line: 1, path: a.go }]
    - name: fine
      language: go
      kind: valid
      files: [{ path: a.go, body: 'fine()' }]
";

fn fixture() -> Catalog {
    let mut demo = pack("demo", &[("one", &["alpha", "beta"])]);
    demo = demo
        .replace("title: DEMO", "title: Demo Rules")
        .replace(
            "intro: x\n  sections",
            "intro: Intro of the pack.\n  sections",
        )
        .replace("title: ONE", "title: One")
        .replace(
            "intro: x\n      rules",
            "intro: Intro of the section.\n      rules",
        );
    Catalog::from_files(
        files(&[
            ("demo/pack.yaml", demo),
            ("demo/one/alpha.yaml", rule("demo/alpha", ALPHA)),
            ("demo/one/beta.yaml", rule("demo/beta", BETA)),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap()
}

#[test]
fn a_file_that_is_not_the_language_of_its_example_is_fenced_as_what_it_is() {
    let catalog = Catalog::from_files(
        files(&[
            ("demo/pack.yaml", pack("demo", &[("one", &["module"])])),
            ("demo/one/module.yaml", rule("demo/module", MODULE)),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();

    let text = pages(&catalog)["rules/demo/module.md"].clone();

    assert!(text.contains("```gomod invalid go.mod\n"), "{text}");
    assert!(text.contains("```toml invalid Cargo.toml\n"), "{text}");
    assert!(text.contains("```yaml invalid rule.yaml\n"), "{text}");
    assert!(text.contains("```go invalid a.go\n"), "{text}");
}

#[test]
fn pages_hold_one_rule_each() {
    let docs = pages(&fixture());
    assert_eq!(
        docs.keys().collect::<Vec<_>>(),
        ["rules/demo/alpha.md", "rules/demo/beta.md"]
    );
    insta::assert_snapshot!(docs["rules/demo/alpha.md"]);
    assert!(
        docs["rules/demo/beta.md"].contains("# Beta is advice\n"),
        "a rule that was a row has a page"
    );
    assert_eq!(
        docs["rules/demo/alpha.md"],
        format!(
            "{}\n\n{}\n",
            lighthouse_report::docs::NOTICE,
            rule_markdown(fixture().rule("demo/alpha").unwrap()).trim_end()
        ),
        "a page is the text of `rule show` under the notice"
    );
}

#[test]
fn docs_never_mention_implementation_details() {
    let text = pages(&fixture())["rules/demo/alpha.md"].clone();
    for hidden in [
        "CP999",
        "evidence",
        "expect",
        "implementation",
        "apiVersion",
    ] {
        assert!(!text.contains(hidden), "{hidden}");
    }
}

#[test]
fn rule_markdown_is_the_entry_at_heading_one() {
    let catalog = fixture();
    let text = rule_markdown(catalog.rule("demo/beta").unwrap());
    assert!(text.starts_with("# Beta is advice\n"));
    assert!(text.contains("· doc"));
}

#[test]
fn context_new() {
    let catalog = fixture();
    let project = ProjectRules {
        checked: ["demo/alpha".to_owned()].into(),
        off: ["demo/beta".to_owned()].into(),
        ..ProjectRules::default()
    };

    let context = Context::new(&catalog, &["demo", "absent"], &project);

    assert_eq!(context.packs.len(), 1, "an unknown pack is skipped");
    let pack = &context.packs[0];
    assert_eq!(
        (pack.id.as_str(), pack.title.as_str()),
        ("demo", "Demo Rules")
    );
    let ids: Vec<&str> = context.rules.iter().map(|r| r.id.as_str()).collect();
    assert_eq!(ids, ["demo/alpha", "demo/beta"]);
    assert_eq!(pack.sections[0].rules[0].id, "demo/alpha");
    assert_eq!(context.rules[0].state, State::Checked);
    assert_eq!(context.rules[1].state, State::Off);
    let plain = Context::new(&catalog, &["demo"], &ProjectRules::default());
    assert_eq!(plain.rules[0].state, State::Unchecked);
}

#[test]
fn rule_doc_new() {
    let catalog = fixture();
    let project = ProjectRules::default();

    let alpha = RuleDoc::new(catalog.rule("demo/alpha").unwrap(), &project);
    let beta = RuleDoc::new(catalog.rule("demo/beta").unwrap(), &project);

    assert_eq!(alpha.requirement, "Alpha MUST hold.");
    assert_eq!(alpha.severity.as_deref(), Some("error"));
    assert_eq!(alpha.check.as_deref(), Some("cel"));
    assert_eq!(alpha.languages, ["go"]);
    assert_eq!(alpha.params[0].name, "limit");
    assert_eq!(alpha.params[0].default, 3);
    assert_eq!(alpha.params[0].language_defaults[0].value, 5);
    assert_eq!(alpha.example_blocks[0].info, "go invalid a.go");
    assert_eq!(
        alpha.example_blocks[0].note.as_deref(),
        Some("invalid with `limit: 1`:")
    );
    assert!(beta.check.is_none() && beta.severity.is_none() && beta.example_blocks.is_empty());
}

#[test]
fn attribute_doc_new() {
    let catalog = lighthouse_test_support::bundled();
    let layout = catalog
        .attributes()
        .iter()
        .find(|a| a.id() == "design/layout")
        .unwrap();
    let set = serde_json::json!({ "blocks": "kind" })
        .as_object()
        .unwrap()
        .clone();
    let project = ProjectRules {
        params: [("design/layout".to_owned(), set)].into(),
        ..ProjectRules::default()
    };

    let doc = AttributeDoc::new(layout, &project);

    assert_eq!(doc.id, "design/layout");
    let blocks = doc.params.iter().find(|p| p.name == "blocks").unwrap();
    assert_eq!(blocks.value, "kind");
    assert_ne!(blocks.default, blocks.value);
    let groups = doc.params.iter().find(|p| p.name == "groups").unwrap();
    assert_eq!(
        groups.value, groups.default,
        "an unset param has its default"
    );
}

#[test]
fn render_params() {
    let catalog = fixture();
    let alpha = RuleDoc::new(
        catalog.rule("demo/alpha").unwrap(),
        &ProjectRules::default(),
    );

    let table = lighthouse_report::docs::render_params(&alpha.params);

    assert!(
        table.contains("| `limit` | `3`; go: `5` | How many. |"),
        "{table}"
    );
    assert_eq!(
        lighthouse_report::docs::render_params(&[]),
        "",
        "no params, no table"
    );
}

#[test]
fn a_default_with_backticks_and_bars_stays_one_code_span_in_one_cell() {
    let param =
        |default: serde_json::Value, own: serde_json::Value| lighthouse_report::docs::ParamDoc {
            name: "patterns".to_owned(),
            description: "Which | where.".to_owned(),
            value: default.clone(),
            default,
            language_defaults: vec![lighthouse_report::docs::LanguageDefault {
                language: "go".to_owned(),
                value: own,
            }],
        };

    let table = lighthouse_report::docs::render_params(&[
        param(serde_json::json!(["x|y", "z"]), serde_json::json!("a|b")),
        param(serde_json::json!(["`a`|b"]), serde_json::json!("`")),
        param(serde_json::json!(["a``b"]), serde_json::json!("``x``")),
    ]);

    let rows: Vec<&str> = table.lines().skip(2).filter(|l| !l.is_empty()).collect();
    assert_eq!(
        rows,
        [
            r#"| `patterns` | `["x\|y","z"]`; go: `"a\|b"` | Which \| where. |"#,
            r#"| `patterns` | ``["`a`\|b"]``; go: ``"`"`` | Which \| where. |"#,
            r#"| `patterns` | ```["a``b"]```; go: ```"``x``"``` | Which \| where. |"#,
        ],
        "{table}"
    );
}

#[test]
fn code() {
    let context = Context::new(&fixture(), &["demo"], &ProjectRules::default());
    let render = |text: &str| {
        let literal = serde_json::to_string(text).unwrap();
        lighthouse_report::docs::render_source(
            "x.j2",
            &format!("{{{{ {literal} | code }}}}"),
            &context,
        )
        .unwrap()
    };

    assert_eq!(render("a|b"), "`a\\|b`\n", "no backtick, as before");
    assert_eq!(render("`a"), "`` `a ``\n", "padded at the start");
    assert_eq!(render("a`"), "`` a` ``\n", "padded at the end");
    assert_eq!(
        render("a``b"),
        "```a``b```\n",
        "longer than the longest run"
    );
    assert_eq!(render(""), "\n", "Markdown has no empty code span");
    assert_eq!(
        render(" a "),
        "`  a  `\n",
        "a renderer strips one space of each end"
    );
    assert_eq!(render("   "), "`   `\n", "all spaces are not stripped");
    assert_eq!(
        render("a\r\nb\nc\rd"),
        "`a b c d`\n",
        "one space for a line ending"
    );

    // A parser reads each row back as exactly the text, line endings as spaces.
    // Except a backslash right before a bar: a table drops one backslash of
    // `\\|` before it reads the span, so no source holds exactly that text.
    let rows = [
        "a|b", "\\", "a\\b", "`a", "a`", "`", "``", "a``b", " a ", "  a  ", " ", "   ", " ` ",
        "a  b", "a\nb", "a\r\nb", "a\rb", " a\n", "\n a", "\n", "|", "||", "`|`",
    ];
    for text in rows {
        let expected = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
        assert_eq!(cell_code(&render(text)), expected, "{text:?}");
    }
}

/// The code the second cell of a one-row table holds when `span` is that
/// cell, with the parser asked for tables; it is an error for the cell to
/// hold anything else, or for the row to have more cells than two.
fn cell_code(span: &str) -> String {
    use comrak::nodes::NodeValue;
    let markdown = format!("| a | b |\n| --- | --- |\n| x | {} |\n", span.trim_end());
    let mut options = comrak::Options::default();
    options.extension.table = true;
    let arena = comrak::Arena::new();
    let root = comrak::parse_document(&arena, &markdown, &options);
    let cells: Vec<_> = root
        .descendants()
        .filter(|n| matches!(n.data.borrow().value, NodeValue::TableCell))
        .collect();
    assert_eq!(cells.len(), 4, "{markdown}");
    let children: Vec<_> = cells[3].children().collect();
    match children.as_slice() {
        [] => String::new(),
        [only] => match &only.data.borrow().value {
            NodeValue::Code(code) => code.literal.clone(),
            other => panic!("{other:?} in {markdown}"),
        },
        more => panic!("{} nodes in {markdown}", more.len()),
    }
}

#[test]
fn render_skill() {
    let catalog = fixture();
    let project = ProjectRules {
        checked: ["demo/alpha".to_owned()].into(),
        ..ProjectRules::default()
    };
    let context = Context::new(&catalog, &["demo"], &project);

    let skill = lighthouse_report::docs::render_skill(&context);

    assert!(skill.starts_with("---\nname: lighthouse\n"), "{skill}");
    assert!(skill.contains("## Active rules (1)"), "{skill}");
    assert!(
        skill.contains("- `demo/alpha` (error) Alpha holds"),
        "{skill}"
    );
    assert!(!skill.contains("demo/beta"), "{skill}");
    assert!(skill.ends_with('\n') && !skill.ends_with("\n\n"));
}

#[test]
fn render_rule_titles_the_entry_at_heading_one() {
    let catalog = fixture();
    let rule = RuleDoc::new(
        catalog.rule("demo/alpha").unwrap(),
        &ProjectRules::default(),
    );

    let text = render_rule(&rule);

    assert!(
        text.starts_with("# Alpha holds\n\n`demo/alpha` · "),
        "{text}"
    );
}

#[test]
fn help_url() {
    let catalog = fixture();

    let alpha = lighthouse_report::docs::help_url(catalog.rule("demo/alpha").unwrap());
    let beta = lighthouse_report::docs::help_url(catalog.rule("demo/beta").unwrap());

    assert_eq!(
        alpha.as_deref(),
        Some("https://github.com/siyul-park/lighthouse/blob/main/docs/rules/demo/alpha.md")
    );
    assert_eq!(
        beta.as_deref(),
        Some("https://github.com/siyul-park/lighthouse/blob/main/docs/rules/demo/beta.md")
    );
    let local = local_catalog();
    assert_eq!(
        lighthouse_report::docs::help_url(local.rule("local/probe").unwrap()),
        None
    );
}

#[test]
fn render_source() {
    let base = guide_fixture();
    let catalog = Catalog::overlay(&base, &local_catalog()).unwrap();
    let project = ProjectRules {
        checked: ["demo/alpha".to_owned(), "local/probe".to_owned()].into(),
        off: ["demo/module".to_owned()].into(),
        ..ProjectRules::default()
    };
    let context = Context::new(&catalog, &["demo", "local"], &project);
    let example = fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs/templates/rules.md.j2"),
    )
    .unwrap();

    let document =
        lighthouse_report::docs::render_source("docs/templates/rules.md.j2", &example, &context)
            .unwrap();

    // A checked, an unchecked and a local rule are listed; the one turned off is not.
    insta::assert_snapshot!(document);
}

#[test]
fn template_error() {
    let context = Context::new(&fixture(), &["demo"], &ProjectRules::default());
    let error = |text: &str| {
        lighthouse_report::docs::render_source("docs/x.md.j2", text, &context)
            .unwrap_err()
            .to_string()
    };

    assert_eq!(
        error("one\nHello {{ packs[0].titel }}\n"),
        "docs/x.md.j2:2:10: undefined value: `packs[0].titel` is undefined"
    );
    assert!(
        error("{% if %}").starts_with("docs/x.md.j2:1:"),
        "{}",
        error("{% if %}")
    );
    assert!(error("{{ 1 | nope }}").contains("unknown filter"));
    assert!(
        error("{% for i in range(1000) %}{% for j in range(1000) %}{% for k in range(1000) %}x{% endfor %}{% endfor %}{% endfor %}").contains("ran out of fuel"),
        "{}",
        error("{% for i in range(1000) %}{% for j in range(1000) %}{% for k in range(1000) %}x{% endfor %}{% endfor %}{% endfor %}")
    );
    // The templates of Lighthouse's own output are not for a project to extend.
    assert!(error("{% extends \"pack\" %}").contains("not found"));
    assert!(error("{% include \"rule\" %}").contains("not found"));
}

#[test]
fn a_template_is_limited_to_64_kib_and_one_of_that_size_cannot_overflow_the_stack() {
    let context = Context::new(&fixture(), &["demo"], &ProjectRules::default());
    let render = |text: &str| lighthouse_report::docs::render_source("x.j2", text, &context);

    let too_big = render(&" ".repeat(64 * 1024 + 1)).unwrap_err().to_string();
    assert_eq!(too_big, "x.j2: the template is larger than 64 KiB");

    // The deepest nesting the limit allows: chained operators, filters,
    // parentheses and blocks. Each ends in an error, none in an abort.
    let fill = |open: &str, close: &str| {
        let unit = open.len() + close.len();
        format!(
            "{}{}",
            open.repeat(64 * 1024 / unit),
            close.repeat(64 * 1024 / unit)
        )
    };
    for text in [
        format!("{{{{ 1{} }}}}", "+1".repeat(32 * 1024 - 4)),
        format!("{{{{ 1{} }}}}", "|abs".repeat(16 * 1024 - 2)),
        format!(
            "{{{{ {}1{} }}}}",
            "(".repeat(32 * 1024 - 4),
            ")".repeat(32 * 1024 - 4)
        ),
        fill("{% if 1 %}", "{% endif %}"),
        fill("[", "]"),
    ] {
        assert!(text.len() <= 64 * 1024, "{}", text.len());
        let _ = render(&text);
    }
}

#[test]
fn the_context_has_every_key_of_its_schema() {
    let schema = lighthouse_model::Schema::bare::<Context>().schema;
    let definitions = &schema["$defs"];
    let context = Context::new(
        lighthouse_test_support::bundled(),
        &["design"],
        &ProjectRules::default(),
    );
    let value = serde_json::to_value(&context).unwrap();
    let keys = |sample: &serde_json::Value| -> Vec<String> {
        let mut keys: Vec<String> = sample.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        keys
    };
    let declared = |name: &str| -> Vec<String> {
        let mut keys: Vec<String> = definitions[name]["properties"]
            .as_object()
            .unwrap_or_else(|| panic!("{name} has no properties: {definitions}"))
            .keys()
            .cloned()
            .collect();
        keys.sort();
        keys
    };
    let all = |path: &[&str]| -> Vec<serde_json::Value> {
        let mut found = vec![value.clone()];
        for key in path {
            found = found
                .iter()
                .flat_map(|v| match &v[*key] {
                    serde_json::Value::Array(items) => items.clone(),
                    other => vec![other.clone()],
                })
                .collect();
        }
        found
    };
    let samples = [
        ("PackDoc", all(&["packs"])),
        ("SectionDoc", all(&["packs", "sections"])),
        ("RuleDoc", all(&["rules"])),
        ("ParamDoc", all(&["rules", "params"])),
        (
            "LanguageDefault",
            all(&["rules", "params", "language_defaults"]),
        ),
        ("AttributeDoc", all(&["packs", "attributes"])),
        ("ExampleBlock", all(&["rules", "example_blocks"])),
    ];
    assert_eq!(keys(&value), ["packs", "rules"]);
    for (name, found) in samples {
        assert!(
            !found.is_empty(),
            "the design pack has no {name} to compare"
        );
        for sample in found {
            assert_eq!(keys(&sample), declared(name), "{name}");
        }
    }
}

#[test]
fn rule_text_is_data_and_never_a_template() {
    let text = BETA.replace(
        "Beta SHOULD be considered.",
        "Beta SHOULD print {{ x }} and {% if y %}.",
    );
    let catalog = Catalog::from_files(
        files(&[
            ("demo/pack.yaml", pack("demo", &[("one", &["beta"])])),
            ("demo/one/beta.yaml", rule("demo/beta", &text)),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap();

    let entry = rule_markdown(catalog.rule("demo/beta").unwrap());
    let page = pages(&catalog)["rules/demo/beta.md"].clone();

    assert!(
        entry.contains("Beta SHOULD print {{ x }} and {% if y %}."),
        "{entry}"
    );
    assert!(
        page.contains("Beta SHOULD print {{ x }} and {% if y %}."),
        "{page}"
    );
}

#[test]
fn committed_docs_match_the_bundled_catalog() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    for (path, text) in pages(lighthouse_test_support::bundled()) {
        let committed = fs::read_to_string(root.join(&path)).unwrap_or_default();
        assert!(
            committed == text,
            "{path} is stale: run `lighthouse docs generate --reference`"
        );
    }
}

fn local_catalog() -> Catalog {
    let probe = "  title: Probe
  context: i
  scope: { subject: symbol }
  requirement: A MUST b.
  severity: error
  check:
    type: cel
    select: symbol
    where: 'true'
    message: x
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: x }]
";
    Catalog::from_local(
        files(&[("probe.yaml", rule("local/probe", probe))]),
        &lighthouse_test_support::cel(),
    )
    .unwrap()
}

fn guide_fixture() -> Catalog {
    let demo = pack("demo", &[("one", &["alpha", "beta", "module"])])
        .replace("title: DEMO", "title: Demo Rules")
        .replace("title: ONE", "title: One")
        .replace(
            "intro: x\n      rules",
            "intro: Intro of the section.\n      rules",
        );
    Catalog::from_files(
        files(&[
            ("demo/pack.yaml", demo),
            ("demo/one/alpha.yaml", rule("demo/alpha", ALPHA)),
            ("demo/one/beta.yaml", rule("demo/beta", BETA)),
            ("demo/one/module.yaml", rule("demo/module", MODULE)),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap()
}

fn fixed_fixture() -> Catalog {
    let gamma = "  title: Gamma order
  context: Orders gamma.
  scope: { subject: file }
  requirement: Gamma MUST come first.
  severity: error
  check:
    type: cel
    select: file
    where: 'true'
    message: m
  fix:
    safety: safe
    type: cel
    edits: '[remove(request.finding.symbol)]'
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{ path: a.go, source: testdata/bad.go }]
      expect: [{ line: 1 }]
      fixed: [{ path: a.go, body: 'second()\\nfirst()' }]
      expect: [{ line: 1 }]
    - name: good
      language: go
      kind: valid
      files: [{ path: a.go, body: 'good()' }]
    - name: bad rust
      language: rust
      kind: invalid
      files: [{ path: a.rs, source: testdata/bad.rs }]
      expect: [{ line: 1 }]
    - name: inline
      language: python
      kind: valid
      files: [{ path: a.py, body: 'pass' }]
";
    Catalog::from_files(
        files(&[
            ("demo/pack.yaml", pack("demo", &[("one", &["gamma"])])),
            ("demo/one/gamma.yaml", rule("demo/gamma", gamma)),
            ("demo/one/testdata/bad.go", "first()\nsecond()\n".to_owned()),
            ("demo/one/testdata/bad.rs", "first();\n".to_owned()),
        ]),
        &lighthouse_test_support::cel(),
    )
    .unwrap()
}

#[test]
fn a_fixable_rule_shows_a_diff_and_names_other_languages() {
    let text = pages(&fixed_fixture())["rules/demo/gamma.md"].clone();
    assert!(
        text.contains("`demo/gamma` · file · error · cel · fix: safe"),
        "{text}"
    );
    assert!(text.contains("```diff\n--- a/a.go\n+++ b/a.go\n"), "{text}");
    assert!(text.contains("+second()"), "{text}");
    assert!(!text.contains("```go valid"), "{text}");
    assert!(text.contains("Also: rust, python"), "{text}");
}

#[test]
fn help_path_is_the_page_of_the_rule() {
    let catalog = fixture();
    assert_eq!(
        help_path(catalog.rule("demo/alpha").unwrap()),
        "docs/rules/demo/alpha.md"
    );
    assert_eq!(
        help_path(catalog.rule("demo/beta").unwrap()),
        "docs/rules/demo/beta.md",
        "a rule that is only advice has its page too"
    );
}

#[test]
fn the_fix_operations_page_documents_every_operation_and_the_orders() {
    let page = fix_operations_markdown();

    for op in OPERATIONS {
        assert!(page.contains(&format!("## `{}`", op.name)), "{}", op.name);
        for param in op.params {
            assert!(page.contains(&format!("| `{}` |", param.name)));
        }
    }
    assert!(page.contains("## Orders"));
    assert!(page.contains("design/layout"));
    assert!(page.contains("returns a list of edits"));
    assert!(page.contains("`rpc` type"));
    assert!(page.contains("type: command"));
    assert!(page.starts_with("<!-- Generated by `lighthouse docs generate --reference`"));
}

#[test]
fn cel_functions_markdown() {
    let page = lighthouse_report::docs::cel_functions_markdown(&[FunctionDoc {
        library: "p/lib".to_owned(),
        version: "1.2.3".to_owned(),
        name: "f.go".to_owned(),
        signatures: vec!["f.go(int) -> int".to_owned()],
        doc: "Goes.".to_owned(),
        example: "f.go(1) == 1".to_owned(),
        step: 3,
    }]);

    assert!(page.contains("## `p/lib` 1.2.3"));
    assert!(page.contains("### `f.go` (step 3)"));
    assert!(page.contains("- `f.go(int) -> int`"));
    assert!(page.starts_with("<!-- Generated by `lighthouse docs generate --reference`"));
}

#[test]
fn attributes_markdown() {
    use lighthouse_spec::{AttributeSubject, Languages, Native, Observer};
    let native = Native {
        subject: AttributeSubject::Symbol,
        field: "name_key".to_owned(),
        description: "the name folded".to_owned(),
        schema: serde_json::json!({ "type": "string" }),
        version: 2,
        capability: None,
        languages: Languages::All,
        citation: "Unicode TR15".to_owned(),
        kind: lighthouse_spec::NativeKind::Measure,
        measured: None,
        by: Observer::Host,
    };

    let page = lighthouse_report::docs::attributes_markdown(&[native], &[]);

    assert!(page.contains("## symbol"));
    assert!(
        page.contains(
            "| `name_key` | native | measure | `{\"type\":\"string\"}` | all |  | Unicode TR15 | 2 | host |"
        ),
        "{page}"
    );
    assert!(page.contains("- `name_key`: the name folded"));
}
