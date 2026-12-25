//! The fix of `design/top-down-order` orders a file at once: what is called or
//! held goes after what explains it, and a hidden declaration stays.

use std::fmt::Write;

use predicates::prelude::*;
use tempfile::TempDir;

use crate::fix::{go_project, rust_project};
use crate::support::{lighthouse, read, records, stdout};

const RULE: &str = "design/top-down-order";

/// Runs `check --fix` over the findings of `rules`, unsafe fixes too.
fn fix(dir: &TempDir, rules: &[&str]) -> assert_cmd::assert::Assert {
    let mut command = lighthouse(dir.path());
    command.args(["check", "--fix", "--unsafe-fixes"]);
    for rule in rules {
        command.args(["--rule", rule]);
    }
    command
        .assert()
        .success()
        .stderr(predicate::str::contains("rolled back").not())
}

/// `Top` calls the first of `calls` private functions, each calling the next;
/// all of them stand in the reverse order.
fn chain(calls: usize, order: impl Fn(Vec<String>) -> Vec<String>) -> String {
    let mut functions = vec!["func Top() int { return c1() }\n".to_owned()];
    for n in 1..calls {
        let mut one = String::new();
        writeln!(one, "func c{n}() int {{ return c{}() }}", n + 1).unwrap();
        functions.push(one);
    }
    functions.push(format!("func c{calls}() int {{ return 1 }}\n"));
    format!("package demo\n\n{}", order(functions).join("\n"))
}

#[test]
fn a_long_chain_of_calls_is_ordered_at_once() {
    let reversed = chain(100, |f| f.into_iter().rev().collect());
    let dir = go_project(&[("a.go", &reversed)], "");

    fix(&dir, &[RULE]);

    let ordered = chain(100, |f| f);
    assert_eq!(read(&dir, "a.go"), ordered);
    fix(&dir, &[RULE]).stderr(predicate::str::contains("fixed ").not());
    assert_eq!(read(&dir, "a.go"), ordered);
}

/// `L` calls `x`, which calls `d1` and `d2`; all three stand above their
/// callers.
const HIDDEN: &str = "package demo

func d1() int { return 1 }

func d2() int { return 2 }

func x() int { return d1() + d2() }

func L() int { return x() }
";

/// `x` stays, what it calls goes after it, and it is not moved below `L`.
const HELD: &str = "package demo

func x() int { return d1() + d2() }

func d1() int { return 1 }

func d2() int { return 2 }

func L() int { return x() }
";

#[test]
fn a_declaration_a_directive_hides_stays_and_its_callees_follow_it() {
    let allowed = "// lighthouse:disable-next-line design/top-down-order -- kept first\nfunc x()";
    let source = HIDDEN.replace("func x()", allowed);
    let dir = go_project(&[("a.go", &source)], "");

    fix(&dir, &[RULE]);

    assert_eq!(read(&dir, "a.go"), HELD.replace("func x()", allowed));
}

#[test]
fn a_declaration_a_judgment_hides_stays_and_its_callees_follow_it() {
    let dir = go_project(&[("a.go", HIDDEN)], "");
    let found = records(&stdout(lighthouse(dir.path()).args([
        "check", "--format", "json", "--detail", "full", "--rule", RULE,
    ])));
    let of_x = found[0]["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["message"].as_str().unwrap().contains("function x "))
        .unwrap()["fingerprint"]
        .as_str()
        .unwrap()
        .to_owned();
    lighthouse(dir.path())
        .args(["review", "resolve", &of_x, "--judgment", "pass"])
        .assert()
        .success();

    fix(&dir, &[RULE]);

    assert_eq!(read(&dir, "a.go"), HELD);
    lighthouse(dir.path())
        .args(["check", "--rule", RULE])
        .assert()
        .success()
        .stdout(predicate::str::contains("function x ").not());
}

#[test]
fn the_groups_and_the_order_of_callers_reach_a_fixed_point_together() {
    let source = "package demo

func size() int { return limit() }

func limit() int { return 1 }

type node struct{}

type Tree struct{ root node }

func Build() int { return size() }
";
    let dir = go_project(&[("a.go", source)], "");
    let rules = [RULE, "design/declaration-groups"];

    fix(&dir, &rules);

    let ordered = read(&dir, "a.go");
    fix(&dir, &rules).stderr(predicate::str::contains("fixed ").not());
    assert_eq!(read(&dir, "a.go"), ordered);
    lighthouse(dir.path())
        .args([
            "check",
            "--rule",
            RULE,
            "--rule",
            "design/declaration-groups",
        ])
        .assert()
        .success()
        .stdout(predicate::str::contains("design/").not());
}

#[test]
fn a_type_with_an_impl_beside_it_stays_and_says_why() {
    let source = "struct Inner;\n\nimpl Inner {\n    fn run(&self) {}\n}\n\nstruct Plain;\n\npub struct Outer {\n    inner: Inner,\n    plain: Plain,\n}\n";
    let dir = rust_project(source, "");

    fix(&dir, &[RULE]).stderr(predicate::str::contains(
        "a block of its own holds members of `Inner`",
    ));

    assert_eq!(
        read(&dir, "src/lib.rs"),
        "struct Inner;\n\nimpl Inner {\n    fn run(&self) {}\n}\n\npub struct Outer {\n    inner: Inner,\n    plain: Plain,\n}\n\nstruct Plain;\n"
    );
}

#[test]
fn a_helper_one_of_whose_callers_it_cannot_follow_stays() {
    let source = "fn helper() -> u8 {\n    1\n}\n\nfn other() -> u8 {\n    2\n}\n\npub fn first() -> u8 {\n    helper() + other()\n}\n\npub struct Store;\n\nimpl Store {\n    pub fn run(&self) -> u8 {\n        helper()\n    }\n}\n";
    let params = "params = { shared_after_last_caller = true }";
    let dir = rust_project(
        source,
        &format!("[rules]\n\"{RULE}\" = {{ level = \"warn\", {params} }}\n"),
    );

    fix(&dir, &[RULE]).stderr(predicate::str::contains(
        "`helper` and `run` are not in the same block",
    ));

    let fixed = read(&dir, "src/lib.rs");
    let at = |item: &str| fixed.find(item).unwrap();
    assert!(at("fn helper") < at("pub fn first"), "{fixed}");
    assert!(at("pub fn first") < at("fn other"), "{fixed}");
}

#[test]
fn a_type_whose_impl_is_on_one_line_stays_and_says_why() {
    let source = "struct Inner;\n\nimpl Inner { fn run(&self) {} }\n\npub struct Outer {\n    inner: Inner,\n}\n";
    let dir = rust_project(source, "");

    fix(&dir, &[RULE]).stderr(predicate::str::contains(
        "a block of its own holds members of `Inner`",
    ));

    assert_eq!(read(&dir, "src/lib.rs"), source);
}
