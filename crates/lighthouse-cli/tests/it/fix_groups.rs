//! The safe reorder of `design/declaration-groups` over Go files with
//! parenthesized declarations, which it moves as one unit or declines to move.

use crate::support::{lighthouse, read, write};
use predicates::prelude::*;

use crate::fix::{go_project, rust_project};

const ISLAND: &str = "package demo\n\nconst (\n\tModeA = \"a\"\n\tModeB = \"b\"\n)\n\nfunc Public() int { return 1 }\n\ntype One struct{}\n\ntype Two struct{}\n\ntype Three struct{}\n";
const ISLAND_ORDERED: &str = "package demo\n\ntype One struct{}\n\ntype Two struct{}\n\ntype Three struct{}\n\nconst (\n\tModeA = \"a\"\n\tModeB = \"b\"\n)\n\nfunc Public() int { return 1 }\n";

const MIXED: &str =
    "package demo\n\nconst (\n\tmodeB = \"b\"\n\tModeA = \"a\"\n)\n\ntype One struct{}\n";

const MISORDERED: &str = "package sub\n\nfunc helper() int { return 1 }\n\ntype Service struct{}\n\nfunc (s *Service) Run() int { return helper() }\n";
const ORDERED: &str = "package sub\n\ntype Service struct{}\n\nfunc (s *Service) Run() int { return helper() }\n\nfunc helper() int { return 1 }\n";

#[test]
fn a_const_group_moves_as_one_unit_and_the_file_converges() {
    let dir = go_project(&[("grouped.go", ISLAND)], "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stderr(predicate::str::contains("rolled back").not())
        .stderr(predicate::str::contains(
            "fixed design/declaration-groups [safe] grouped.go",
        ));

    assert_eq!(read(&dir, "grouped.go"), ISLAND_ORDERED);
    lighthouse(dir.path())
        .args(["check", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stdout(predicate::str::contains("declaration-groups").not());
}

#[test]
fn a_group_that_mixes_groups_is_declined_with_its_reason_and_other_files_still_apply() {
    let dir = go_project(&[("mixed.go", MIXED), ("sub/b.go", MISORDERED)], "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("rolled back").not())
        .stderr(predicate::str::contains(
            "`modeB` and `ModeA` of one grouped declaration are ordered against their file order",
        ))
        .stderr(predicate::str::contains("split it"));

    assert_eq!(read(&dir, "mixed.go"), MIXED, "nothing is displaced");
    assert_eq!(read(&dir, "sub/b.go"), ORDERED);
}

/// `ISLAND` with a doc above its group and a free comment above the function,
/// each a block comment of two lines.
const DOCUMENTED: &str = "package demo\n\n/* The modes,\n   both of them. */\nconst (\n\tModeA = \"a\"\n\tModeB = \"b\"\n)\n\n/* Free,\n   of Public. */\n\nfunc Public() int { return 1 }\n\ntype One struct{}\n\ntype Two struct{}\n\ntype Three struct{}\n";
const DOCUMENTED_ORDERED: &str = "package demo\n\ntype One struct{}\n\ntype Two struct{}\n\ntype Three struct{}\n\n/* The modes,\n   both of them. */\nconst (\n\tModeA = \"a\"\n\tModeB = \"b\"\n)\n\n/* Free,\n   of Public. */\n\nfunc Public() int { return 1 }\n";

#[test]
fn a_move_in_a_crlf_file_takes_its_block_comments_along() {
    let crlf = |text: &str| text.replace('\n', "\r\n");
    let dir = go_project(&[("grouped.go", &crlf(DOCUMENTED))], "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "fixed design/declaration-groups [safe] grouped.go",
        ));

    assert_eq!(read(&dir, "grouped.go"), crlf(DOCUMENTED_ORDERED));
}

/// The shape of cel's `common/decls`: a group of private consts, a type whose
/// private method the group order moves away from its public ones, a free
/// function between the methods, public types after them and a constructor.
const DECLS: &str = "package demo

const (
	limitLow  = 1
	limitHigh = 9
)

// Overload is a callable.
type Overload struct{ n int }

// ID names the overload.
func (o *Overload) ID() int { return o.n }

func bound(n int) int { return min(max(n, limitLow), limitHigh) }

// Size bounds the overload.
func (o *Overload) Size() int { return o.n }

func (o *Overload) bounded() int { return o.n + 1 }

// Function groups overloads.
type Function struct{ overloads []*Overload }

// NewFunction returns a function without overloads.
func NewFunction() *Function { return &Function{} }

// Count reports the overloads.
func (f *Function) Count() int { return len(f.overloads) }
";

const LAYOUT: &str = "[rules]\n\"design/top-down-order\" = \"warn\"\n";

/// How many findings of `rule` the project has.
fn findings(dir: &tempfile::TempDir, rule: &str) -> usize {
    let found = lighthouse(dir.path())
        .args(["check", "--rule", rule])
        .output()
        .unwrap();
    String::from_utf8(found.stdout)
        .unwrap()
        .lines()
        .filter(|line| line.contains(&format!(" {rule}: ")))
        .count()
}

#[test]
fn the_group_order_and_the_layout_agree_on_a_real_file_and_reach_a_fixpoint() {
    let dir = go_project(&[("decls.go", DECLS)], LAYOUT);
    assert_eq!(
        findings(&dir, "design/vertical-distance"),
        1,
        "Size is separated from ID by bound"
    );

    for rule in ["design/declaration-groups", "design/vertical-distance"] {
        lighthouse(dir.path())
            .args(["check", "--fix", "--rule", rule])
            .assert()
            .success()
            .stderr(predicate::str::contains("rolled back").not())
            .stderr(predicate::str::contains("not fixed").not());
    }
    let fixed = read(&dir, "decls.go");
    assert_eq!(findings(&dir, "design/declaration-groups"), 0);
    assert_eq!(findings(&dir, "design/vertical-distance"), 0);

    for rule in ["design/vertical-distance", "design/declaration-groups"] {
        lighthouse(dir.path())
            .args(["check", "--fix", "--rule", rule])
            .assert()
            .success();
    }
    assert_eq!(
        read(&dir, "decls.go"),
        fixed,
        "the fixes do not undo each other"
    );
    let owners: Vec<&str> = fixed
        .lines()
        .filter(|line| line.starts_with("func "))
        .collect();
    assert_eq!(
        owners,
        [
            "func (o *Overload) ID() int { return o.n }",
            "func (o *Overload) Size() int { return o.n }",
            "func (o *Overload) bounded() int { return o.n + 1 }",
            "func NewFunction() *Function { return &Function{} }",
            "func (f *Function) Count() int { return len(f.overloads) }",
            "func bound(n int) int { return min(max(n, limitLow), limitHigh) }",
        ],
        "types first, then one block per type in declaration order, then the free functions"
    );
}

#[test]
fn a_rust_file_with_parentheses_is_reordered_as_before() {
    let source = "pub fn run() -> u8 {\n    helper((1, 2))\n}\n\npub struct Store(u8, (u8, u8));\n\nfn helper(pair: (u8, u8)) -> u8 {\n    pair.0\n}\n";
    let dir = rust_project(source, "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stderr(predicate::str::contains("rolled back").not());

    assert_eq!(
        read(&dir, "src/lib.rs"),
        "pub struct Store(u8, (u8, u8));\n\npub fn run() -> u8 {\n    helper((1, 2))\n}\n\nfn helper(pair: (u8, u8)) -> u8 {\n    pair.0\n}\n"
    );
}

const COMMENTED: &str = "// helper comment\n// second line\nfn helper() -> u8 { 1 }\n\n// Run comment\npub fn run() -> u8 { helper() }\n\n// Store comment\npub struct Store;\n";
const COMMENTED_ORDERED: &str = "// Store comment\npub struct Store;\n\n// Run comment\npub fn run() -> u8 { helper() }\n\n// helper comment\n// second line\nfn helper() -> u8 { 1 }\n";

#[test]
fn a_rust_reorder_moves_the_plain_comments_with_their_items() {
    let dir = rust_project(COMMENTED, "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stderr(predicate::str::contains("rolled back").not());

    assert_eq!(read(&dir, "src/lib.rs"), COMMENTED_ORDERED);
}

#[test]
fn the_group_order_and_the_layout_agree_on_a_rust_file_with_comments() {
    let dir = rust_project(COMMENTED, "[rules]\n\"design/top-down-order\" = \"warn\"\n");

    for rule in ["design/declaration-groups", "design/top-down-order"] {
        lighthouse(dir.path())
            .args(["check", "--fix", "--rule", rule])
            .assert()
            .success();
    }
    assert_eq!(read(&dir, "src/lib.rs"), COMMENTED_ORDERED);
    assert_eq!(findings(&dir, "design/declaration-groups"), 0);
    assert_eq!(findings(&dir, "design/top-down-order"), 0);
}

/// 500 types, then their methods in the reverse order of the types: every
/// block but one is displaced, the shape that made the old expression crawl.
fn reversed_blocks(types: usize) -> String {
    let mut text = String::from("package big\n\n");
    for i in 0..types {
        text.push_str(&format!("type T{i} struct{{}}\n\n"));
    }
    for i in (0..types).rev() {
        text.push_str(&format!("func (t *T{i}) Run() int {{ return {i} }}\n\n"));
    }
    text
}

/// The number in the line of `--timings` that ends `(N check(s))` or begins
/// `timings: fix rounds N`: the work the fix run did.
fn timed(stderr: &str, prefix: &str, suffix: &str) -> usize {
    stderr
        .lines()
        .find_map(|line| {
            let rest = line.strip_prefix(prefix)?;
            let rest = rest.strip_suffix(suffix).unwrap_or(rest);
            rest.rsplit(' ')
                .next()?
                .trim_start_matches('(')
                .parse()
                .ok()
        })
        .unwrap_or_else(|| panic!("no `{prefix}` line in:\n{stderr}"))
}

#[test]
fn a_file_of_a_thousand_reversed_declarations_is_ordered_in_bounded_work() {
    let source = reversed_blocks(500);
    let dir = go_project(&[("big.go", &source)], "");

    let out = lighthouse(dir.path())
        .args([
            "check",
            "--fix",
            "--timings",
            "--rule",
            "design/declaration-groups",
        ])
        .assert()
        .success()
        .get_output()
        .clone();

    let stderr = String::from_utf8_lossy(&out.stderr);
    let rounds = timed(&stderr, "timings: fix rounds ", "");
    let checks = timed(&stderr, "timings: fix checks ", " check(s))");
    // One reorder settles the file: the work is the rounds and the checks, not
    // a function of the 1000 declarations.
    assert!(rounds <= MAX_ORDER_ROUNDS, "{rounds} rounds:\n{stderr}");
    assert!(checks <= MAX_ORDER_CHECKS, "{checks} checks:\n{stderr}");
    // An incomplete check would exit 3, so success says the file is ordered.
    lighthouse(dir.path())
        .args(["check", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stdout(predicate::str::contains("declaration-groups").not());
}

/// The rounds and whole checks the reorder of one file takes (one each), with room for a
/// follow-up round.
const MAX_ORDER_ROUNDS: usize = 2;
const MAX_ORDER_CHECKS: usize = 3;

const CALLER_FIRST: &str =
    "package demo\n\nfunc Run() int { return helper() }\n\nfunc helper() int { return 1 }\n";
const HELPER_FIRST: &str =
    "package demo\n\nfunc helper() int { return 1 }\n\nfunc Run() int { return helper() }\n";
const PRIVATE_FIRST: &str = "[rules]\n\"design/top-down-order\" = \"warn\"\n\"design/declaration-groups\" = \"warn\"\n[attributes.\"design/layout\"]\nparams = { groups = [\"private-function\", \"public-function\"] }\n";

#[test]
fn the_readers_follow_the_group_order_the_project_set_for_the_layout_attribute() {
    let plain = go_project(&[("a.go", HELPER_FIRST)], LAYOUT);
    assert_eq!(
        findings(&plain, "design/top-down-order"),
        1,
        "helper precedes its caller"
    );
    assert_eq!(findings(&plain, "design/declaration-groups"), 1);

    let set = go_project(&[("a.go", HELPER_FIRST)], PRIVATE_FIRST);
    assert_eq!(
        findings(&set, "design/declaration-groups"),
        0,
        "the project puts private functions first"
    );
    assert_eq!(
        findings(&set, "design/top-down-order"),
        0,
        "the readers judge by the same order, set once"
    );
}

#[test]
fn an_order_set_for_the_group_rule_is_met_by_both_fixes_and_they_converge() {
    let dir = go_project(&[("a.go", CALLER_FIRST)], PRIVATE_FIRST);
    assert_eq!(findings(&dir, "design/declaration-groups"), 1);
    assert_eq!(
        findings(&dir, "design/top-down-order"),
        0,
        "the order wants the helper first"
    );

    for rule in [
        "design/declaration-groups",
        "design/top-down-order",
        "design/declaration-groups",
    ] {
        lighthouse(dir.path())
            .args(["check", "--fix", "--rule", rule])
            .assert()
            .success()
            .stderr(predicate::str::contains("rolled back").not());
    }
    assert_eq!(read(&dir, "a.go"), HELPER_FIRST);
    assert_eq!(findings(&dir, "design/declaration-groups"), 0);
    assert_eq!(findings(&dir, "design/top-down-order"), 0);
}

#[test]
fn an_order_set_on_a_reader_is_refused_it_belongs_to_the_layout_attribute() {
    let dir = go_project(
        &[("a.go", HELPER_FIRST)],
        "[rules]\n\"design/top-down-order\" = { level = \"warn\", params = { groups = [\"public-function\"] } }\n",
    );
    lighthouse(dir.path())
        .arg("check")
        .assert()
        .failure()
        .stderr(predicate::str::contains("unknown param `groups`"));
}

const OTHER_HELPER_FIRST: &str =
    "package demo\n\nfunc other() int { return 1 }\n\nfunc Other() int { return other() }\n";
const PRIVATE_FIRST_FOR_B: &str = "[rules]\n\"design/top-down-order\" = \"warn\"\n\"design/declaration-groups\" = \"warn\"\n[[overrides]]\nfiles = [\"b.go\"]\n[overrides.attributes.\"design/layout\"]\nparams = { groups = [\"private-function\", \"public-function\"] }\n";

/// How many findings of `rule` the project has in `file`.
fn findings_in(dir: &tempfile::TempDir, rule: &str, file: &str) -> usize {
    let found = lighthouse(dir.path())
        .args(["check", "--rule", rule, file])
        .output()
        .unwrap();
    String::from_utf8(found.stdout)
        .unwrap()
        .lines()
        .filter(|line| line.contains(&format!(" {rule}: ")))
        .count()
}

#[test]
fn an_override_of_the_group_order_for_a_file_changes_the_layout_at_that_file_only() {
    let dir = go_project(
        &[("a.go", HELPER_FIRST), ("b.go", OTHER_HELPER_FIRST)],
        PRIVATE_FIRST_FOR_B,
    );
    assert_eq!(findings_in(&dir, "design/declaration-groups", "a.go"), 1);
    assert_eq!(findings_in(&dir, "design/declaration-groups", "b.go"), 0);
    assert_eq!(
        findings_in(&dir, "design/top-down-order", "a.go"),
        1,
        "the default order puts the caller first"
    );
    assert_eq!(
        findings_in(&dir, "design/top-down-order", "b.go"),
        0,
        "the layout judges b.go by the order the override sets for it"
    );

    for rule in [
        "design/declaration-groups",
        "design/top-down-order",
        "design/declaration-groups",
    ] {
        lighthouse(dir.path())
            .args(["check", "--fix", "--rule", rule])
            .assert()
            .success()
            .stderr(predicate::str::contains("rolled back").not());
    }
    assert_eq!(read(&dir, "a.go"), CALLER_FIRST);
    assert_eq!(read(&dir, "b.go"), OTHER_HELPER_FIRST);
    assert_eq!(findings(&dir, "design/declaration-groups"), 0);
    assert_eq!(findings(&dir, "design/top-down-order"), 0);
}

/// Several impl blocks of one type, a trait, a `#[cfg(test)]` module and
/// free functions, with doc comments and attributes, the free `key` first.
const IMPLS: &str = r#"fn key(n: u8) -> u8 {
    n
}

use std::collections::BTreeMap;

/// Proposes.
#[derive(Debug)]
pub struct Proposer {
    n: u8,
}

impl Proposer {
    /// Builds one.
    pub fn new() -> Self {
        Self { n: 0 }
    }

    /// Runs.
    #[must_use]
    pub fn run(&self) -> u8 {
        self.helper() + key(1)
    }
}

/// A trait.
pub trait Named {
    fn name(&self) -> u8;
}

impl Proposer {
    fn helper(&self) -> u8 {
        self.n
    }

    pub fn second(&self) -> BTreeMap<u8, u8> {
        BTreeMap::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs() {
        assert_eq!(Proposer::new().run(), 1);
    }
}

impl Proposer {
    /// Third.
    #[allow(dead_code)]
    pub fn third(&self) -> u8 {
        key(2)
    }
}

impl Named for Proposer {
    fn name(&self) -> u8 {
        1
    }
}

pub fn public_free() -> u8 {
    key(3)
}

const LIMIT: u8 = 3;
"#;

/// The lines that hold text, sorted: what a reorder must not change.
fn declarations(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_owned)
        .collect();
    lines.sort();
    lines
}

#[test]
fn proposals_of_two_order_rules_over_several_impl_blocks_keep_every_declaration() {
    let dir = rust_project(IMPLS, "[rules]\n\"design/top-down-order\" = \"warn\"\n");

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .assert()
        .stderr(predicate::str::contains("rolled back").not());
    let fixed = read(&dir, "src/lib.rs");
    assert_eq!(declarations(&fixed), declarations(IMPLS), "a permutation");
    assert_ne!(fixed, IMPLS, "the file was reordered");

    lighthouse(dir.path())
        .args(["check", "--fix"])
        .output()
        .unwrap();
    assert_eq!(read(&dir, "src/lib.rs"), fixed, "the second fix is a no-op");
}

/// A constant after its type and a constructor after a method: two findings,
/// of which the constructor's is the late one.
const LATE: &str = "pub struct Store;\n\nconst LIMIT: u8 = 3;\n\nimpl Store {\n    pub fn get(&self) -> u8 {\n        LIMIT\n    }\n\n    /// New.\n    #[must_use]\n    pub fn new() -> Self {\n        Store\n    }\n}\n";
const LATE_ORDERED: &str = "const LIMIT: u8 = 3;\n\npub struct Store;\n\nimpl Store {\n    /// New.\n    #[must_use]\n    pub fn new() -> Self {\n        Store\n    }\n\n    pub fn get(&self) -> u8 {\n        LIMIT\n    }\n}\n";

#[test]
fn a_late_constructor_is_placed_by_the_one_fix_of_its_file() {
    let dir = rust_project(LATE, "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .success()
        .stderr(predicate::str::contains("(2 findings)"))
        .stderr(predicate::str::contains(
            "1 fix(es) applied for 2 findings, 0 left alone",
        ));

    assert_eq!(read(&dir, "src/lib.rs"), LATE_ORDERED);
}

/// `LATE` with its constructor's finding allowed by a directive.
const ALLOWED: &str = "pub struct Store;\n\nconst LIMIT: u8 = 3;\n\nimpl Store {\n    pub fn get(&self) -> u8 {\n        LIMIT\n    }\n\n    /// New.\n    #[must_use]\n    // lighthouse:disable-next-line design/declaration-groups -- kept\n    pub fn new() -> Self {\n        Store\n    }\n}\n";
const ALLOWED_ORDERED: &str = "const LIMIT: u8 = 3;\n\npub struct Store;\n\nimpl Store {\n    pub fn get(&self) -> u8 {\n        LIMIT\n    }\n\n    /// New.\n    #[must_use]\n    // lighthouse:disable-next-line design/declaration-groups -- kept\n    pub fn new() -> Self {\n        Store\n    }\n}\n";

#[test]
fn a_declaration_whose_finding_a_directive_allows_stays_until_the_directive_goes() {
    let dir = rust_project(ALLOWED, "");
    let fix = ["check", "--fix", "--rule", "design/declaration-groups"];

    lighthouse(dir.path()).args(fix).assert().success();

    assert_eq!(read(&dir, "src/lib.rs"), ALLOWED_ORDERED);
    assert_eq!(findings(&dir, "design/declaration-groups"), 0);

    let free = ALLOWED_ORDERED.replace(
        "    // lighthouse:disable-next-line design/declaration-groups -- kept\n",
        "",
    );
    write(dir.path(), "src/lib.rs", &free);
    lighthouse(dir.path()).args(fix).assert().success();

    assert_eq!(read(&dir, "src/lib.rs"), LATE_ORDERED);
}

/// A group of constants between a function and the types, the finding of one
/// spec of which is allowed.
const ALLOWED_SPEC: &str = "package demo\n\nfunc Public() int { return 1 }\n\nconst (\n\tModeA = \"a\"\n\t// lighthouse:disable-next-line design/declaration-groups -- kept\n\tModeB = \"b\"\n)\n\ntype One struct{}\n\ntype Two struct{}\n\ntype Three struct{}\n";
const ALLOWED_SPEC_ORDERED: &str = "package demo\n\nconst (\n\tModeA = \"a\"\n\t// lighthouse:disable-next-line design/declaration-groups -- kept\n\tModeB = \"b\"\n)\n\ntype One struct{}\n\ntype Two struct{}\n\ntype Three struct{}\n\nfunc Public() int { return 1 }\n";

#[test]
fn a_grouped_declaration_with_an_allowed_spec_stays_as_one() {
    let dir = go_project(&[("grouped.go", ALLOWED_SPEC)], "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "`ModeA` is declared together with `ModeB`, whose finding is hidden",
        ));

    assert_eq!(read(&dir, "grouped.go"), ALLOWED_SPEC_ORDERED);
}

/// The constructor is in another `impl` block than the first method.
const ACROSS: &str = "pub struct Store;\n\nconst LIMIT: u8 = 3;\n\nimpl Store {\n    pub fn get(&self) -> u8 {\n        LIMIT\n    }\n}\n\nimpl Store {\n    pub fn other(&self) -> u8 {\n        1\n    }\n\n    pub fn new() -> Self {\n        Store\n    }\n}\n";
const ACROSS_ORDERED: &str = "const LIMIT: u8 = 3;\n\npub struct Store;\n\nimpl Store {\n    pub fn get(&self) -> u8 {\n        LIMIT\n    }\n}\n\nimpl Store {\n    pub fn other(&self) -> u8 {\n        1\n    }\n\n    pub fn new() -> Self {\n        Store\n    }\n}\n";

#[test]
fn a_late_constructor_of_another_impl_block_is_declined_and_stays() {
    let dir = rust_project(ACROSS, "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "`new` and `get` are not in the same block",
        ))
        .stderr(predicate::str::contains("the fix changes nothing").not());

    assert_eq!(read(&dir, "src/lib.rs"), ACROSS_ORDERED);
    assert_eq!(findings(&dir, "design/declaration-groups"), 1);
}

/// Two types, the constructor of each in another `impl` block than its first
/// method, and nothing else to move.
const TWO_ACROSS: &str = "pub struct Store;\n\npub struct Cache;\n\nimpl Store {\n    pub fn get(&self) {}\n}\n\nimpl Store {\n    pub fn new() -> Self {\n        Store\n    }\n}\n\nimpl Cache {\n    pub fn len(&self) {}\n}\n\nimpl Cache {\n    pub fn new() -> Self {\n        Cache\n    }\n}\n";

#[test]
fn each_declaration_a_reorder_leaves_is_told_its_own_reason() {
    let dir = rust_project(TWO_ACROSS, "");

    lighthouse(dir.path())
        .args(["check", "--fix", "--rule", "design/declaration-groups"])
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "src/lib.rs:10 design/declaration-groups: `new` and `get` are not",
        ))
        .stderr(predicate::str::contains(
            "src/lib.rs:20 design/declaration-groups: `new` and `len` are not",
        ));

    assert_eq!(read(&dir, "src/lib.rs"), TWO_ACROSS);
}

/// A warning, which a judgment can hide, with an `unsafe` reorder by name.
const BY_NAME: &str = r#"apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: local/by-name
spec:
  title: Functions are ordered by name
  context: A reader finds a function by its name.
  scope: { subject: symbol }
  requirement: Functions SHOULD be ordered by name.
  severity: warn
  check:
    type: cel
    select: function
    where: >-
      request.file.symbols.exists(s, s.kind == "function" && s.pos > object.pos && s.name < object.name)
    message: "{{ object.name }} comes after a later name"
  fix:
    type: cel
    safety: unsafe
    edits: '[reorder(request.file.symbols.filter(s, s.kind == "function").sortBy(s, s.name))]'
  examples:
    - name: bad
      language: go
      kind: invalid
      files:
        - { path: go.mod, body: "module example.com/demo\n\ngo 1.26\n" }
        - { path: a.go, body: "package demo\n\nfunc b() {}\n\nfunc a() {}\n" }
      expect: [{ line: 3, path: a.go }]
      fixed:
        - { path: a.go, body: "package demo\n\nfunc a() {}\n\nfunc b() {}\n" }
    - name: good
      language: go
      kind: valid
      files:
        - { path: go.mod, body: "module example.com/demo\n\ngo 1.26\n" }
        - { path: a.go, body: "package demo\n\nfunc a() {}\n\nfunc b() {}\n" }
"#;

#[test]
fn a_declaration_whose_finding_a_judgment_hides_stays_in_a_reorder() {
    let source = "package demo\n\nfunc Cc() {}\n\nfunc Bb() {}\n\nfunc Aa() {}\n";
    let dir = go_project(
        &[("a.go", source)],
        "[rules]\n\"local/by-name\" = \"warn\"\n",
    );
    write(dir.path(), ".lighthouse/rules/by-name.yaml", BY_NAME);
    let found = lighthouse(dir.path())
        .args([
            "check",
            "--format",
            "json",
            "--detail",
            "full",
            "--rule",
            "local/by-name",
        ])
        .output()
        .unwrap();
    let report: serde_json::Value = serde_json::from_slice(&found.stdout)
        .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&found.stderr)));
    let first = report["findings"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["message"] == "Cc comes after a later name")
        .unwrap_or_else(|| panic!("{report}"));
    lighthouse(dir.path())
        .args([
            "review",
            "resolve",
            first["fingerprint"].as_str().unwrap(),
            "--judgment",
            "pass",
            "--reason",
            "read first",
        ])
        .assert()
        .success();

    lighthouse(dir.path())
        .args([
            "check",
            "--fix",
            "--unsafe-fixes",
            "--rule",
            "local/by-name",
        ])
        .assert()
        .success();

    assert_eq!(
        read(&dir, "a.go"),
        "package demo\n\nfunc Cc() {}\n\nfunc Aa() {}\n\nfunc Bb() {}\n"
    );
}
