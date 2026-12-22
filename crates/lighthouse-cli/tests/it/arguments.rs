//! `reference.arguments` names the parameter of the callee each argument is
//! bound to, where the provider of the language resolves the callee.

use std::path::{Path, PathBuf};

use tempfile::TempDir;

use super::checks::{lighthouse, rule, write};

/// One finding for each call with arguments: the name of what it calls and,
/// for each argument, the parameter it is bound to or `-`.
const CHECK: &str = "  check:\n    type: cel\n    select: reference\n    where: object.kind == \"call\" && size(object.arguments) > 0\n    message: \"{{ object.to.name }}({{ object.arguments.map(a, has(a.parameter) ? a.parameter : '-').join(' ') }})\"\n";

/// A project of `files` checked with the rule above by the plugin `id`.
fn project(id: &str, plugin: &Path, files: &[(&str, &str)]) -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "lighthouse.toml",
        &lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"{id}\", path = {:?} }}]\n[sandbox]\nenabled = false\n[rules]\n\"local/probe\" = \"error\"\n",
            plugin.to_str().unwrap()
        )),
    );
    write(
        dir.path(),
        ".lighthouse/rules/probe.yaml",
        &rule(CHECK).replace("subject: file", "subject: reference"),
    );
    for (name, text) in files {
        write(dir.path(), name, text);
    }
    dir
}

/// `<line> <call>(<parameters>)` of each finding, in order.
fn bound(dir: &Path) -> Vec<String> {
    let out = lighthouse(dir).arg("check").output().unwrap();
    let report = String::from_utf8(out.stdout).unwrap();
    assert_eq!(out.status.code(), Some(1), "{report}");
    report
        .lines()
        .filter_map(|line| {
            let (place, message) = line.split_once(": error local/probe: ")?;
            let at = place.split(':').nth(1)?;
            Some(format!("{at} {message}"))
        })
        .collect()
}

fn checked(id: &str, plugin: Option<PathBuf>, files: &[(&str, &str)], expected: &[&str]) {
    let Some(plugin) = plugin else {
        return;
    };
    let dir = project(id, &plugin, files);
    assert_eq!(bound(dir.path()), expected);
}

const GO: &str = r#"package demo

import "strings"

type box struct{}

func (b box) put(item int, tags ...string) {}

type putter interface{ take(int) }

func probe(first int, rest ...string) {}

func pair() (int, string) { return 1, "" }

func both(number int, text string) {}

func blank(_ int, named int) {}

func generic[V any](value V) {}

func curry(outer int) func(int) { return nil }

// A calls them.
func A(p putter, f func(x int), xs []string, b box) {
	probe(1, "a", "b")
	probe(1, xs...)
	both(pair())
	blank(1, 2)
	b.put(1, "a")
	box.put(b, 1, "a")
	generic[int](1)
	p.take(1)
	curry(1)(2)
	_ = append(xs, "a")
	_ = strings.Repeat("a", 2)
}
"#;

#[test]
fn go_names_the_parameter_each_argument_is_bound_to() {
    checked(
        "lang-go",
        lighthouse_test_support::lang_go(),
        &[("go.mod", "module demo\n\ngo 1.22\n"), ("a.go", GO)],
        &[
            "25 probe(first rest rest)",
            "26 probe(first rest)",
            "27 both(-)",
            "28 blank(- named)",
            "29 put(item tags)",
            "30 put(- item tags)",
            "31 generic(value)",
            "32 take(-)",
            "33 curry(outer -)",
            "34 append(- -)",
            "35 Repeat(s count)",
        ],
    );
}

#[test]
fn a_renamed_parameter_is_read_again_by_the_packages_that_call_it() {
    let Some(plugin) = lighthouse_test_support::lang_go() else {
        return;
    };
    let lib = "package lib\n\n// Put puts.\nfunc Put(before int) {}\n";
    let dir = project(
        "lang-go",
        &plugin,
        &[
            ("go.mod", "module demo\n\ngo 1.22\n"),
            ("lib/lib.go", lib),
            (
                "a.go",
                "package demo\n\nimport \"demo/lib\"\n\n// A calls it.\nfunc A() { lib.Put(1) }\n",
            ),
        ],
    );
    assert_eq!(bound(dir.path()), ["6 Put(before)"]);

    write(dir.path(), "lib/lib.go", &lib.replace("before", "after"));

    assert_eq!(bound(dir.path()), ["6 Put(after)"]);
}

const TYPESCRIPT: &str = r#"export function probe(first: number, ...rest: string[]) {}
export function pick({ a }: { a: number }, second: number) {}
export class Box {
  constructor(size: number) {}
  put(this: Box, item: number) {}
}
export function curry(outer: number): (inner: number) => void {
  return () => {};
}
export function a(xs: string[], other: any, box: Box) {
  probe(1, "a", "b");
  probe(1, ...xs);
  pick({ a: 1 }, 2);
  new Box(1);
  box.put(2);
  other.run(1);
  pick(...[{ a: 1 }, 2] as const);
  curry(1)(2);
}
"#;

#[test]
fn typescript_names_the_parameter_each_argument_is_bound_to() {
    checked(
        "lang-typescript",
        lighthouse_test_support::lang_typescript(),
        &[("a.ts", TYPESCRIPT)],
        &[
            "11 probe(first rest rest)",
            "12 probe(first rest)",
            "13 pick(- second)",
            "14 constructor(size)",
            "15 put(item)",
            "16 run(-)",
            "17 pick(-)",
            "18 curry(outer -)",
        ],
    );
}

const PYTHON: &str = r#"def probe(first, second=0, *rest, flag=False, **extra):
    pass


def only(value, /, other):
    pass


class Box:
    def __init__(self, size):
        pass

    def put(self, item):
        pass

    @staticmethod
    def of(value):
        pass


def curry(outer):
    pass


def use(xs, kw, box: Box):
    probe(1, 2, 3, 4, flag=True, more=1)
    probe(1, *xs, 2)
    probe(second=2, first=1)
    probe(**kw)
    only(1, other=2)
    Box(1)
    box.put(2)
    Box.put(box, 2)
    Box.of(3)
    len(xs)
    curry(1)(2)
"#;

#[test]
fn python_names_the_parameter_each_argument_is_bound_to() {
    checked(
        "lang-python",
        lighthouse_test_support::lang_python(),
        &[("a.py", PYTHON)],
        &[
            "26 probe(first second rest rest flag extra)",
            "27 probe(first - -)",
            "28 probe(second first)",
            "29 probe(-)",
            "30 only(value other)",
            "31 __init__(size)",
            "32 put(item)",
            "33 put(self item)",
            "34 of(value)",
            "35 len(-)",
            "36 curry(outer -)",
        ],
    );
}

const RUST: &str = r#"struct Holder;

impl Holder {
    fn put(&self, item: i32) {}
    fn new(size: i32) -> Self {
        Holder
    }
}

fn probe(first: i32, (a, b): (i32, i32), mut third: i32) {}

fn curry(outer: i32) -> fn(i32) {
    |_| {}
}

fn use_them(holder: Holder) {
    probe(1, (2, 3), 4);
    holder.put(1);
    Holder::put(&holder, 2);
    Holder::new(3);
    curry(1)(2);
}
"#;

#[test]
fn rust_names_the_parameter_each_argument_is_bound_to() {
    checked(
        "lang-rust",
        Some(lighthouse_test_support::lang_rust()),
        &[
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", RUST),
        ],
        &[
            "17 probe(first - third)",
            "18 put(item)",
            "19 put(self item)",
            "20 new(size)",
            "21 curry(outer -)",
        ],
    );
}
