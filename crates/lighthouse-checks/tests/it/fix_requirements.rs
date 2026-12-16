//! What a fix requires of the provider of a file, by the language of the
//! file: the block that serves the language decides, not the other blocks.

use lighthouse_model::ucm::{Capability, Requirements};
use lighthouse_spec::Files;

const RULE: &str = "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata:
  name: demo/gated
spec:
  title: Gated
  context: A fix of a language needs what its block says.
  scope: { subject: file }
  requirement: A file MUST NOT be empty.
  severity: error
  check:
    type: cel
    select: file
    where: 'true'
    message: m
  fix:
    safety: safe
    type: cel
    edits: '[remove(request.finding.span)]'
  languages:
    go:
      fix:
        safety: safe
        type: cel
        requires: [complete-references]
        edits: '[remove(request.finding.span)]'
    text: {}
  examples:
    - name: bad
      language: text
      kind: invalid
      files: [{ path: a.txt, body: x }]
      expect: [{ line: 1 }]
      fixed: [{ path: a.txt, body: y }]
    - name: good
      language: text
      kind: valid
      files: [{ path: a.txt, body: y }]
";

const PACK: &str = "apiVersion: lighthouse/v1alpha1\nkind: Pack\nmetadata:\n  name: demo\nspec:\n  title: Demo\n  intro: x\n  sections:\n    - name: s\n      title: S\n      intro: x\n      rules: [gated]\n";

fn files() -> Files {
    [("demo/pack.yaml", PACK), ("demo/s/gated.yaml", RULE)]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[test]
fn a_fixer_requires_what_the_fix_of_the_language_says_and_the_manifest_what_all_say() {
    let registry = lighthouse_test_support::with_packs(files());
    let fixer = registry.fixer("demo/gated").unwrap();

    assert_eq!(
        fixer
            .requirements_in("go")
            .capabilities()
            .collect::<Vec<_>>(),
        [Capability::CompleteReferences]
    );
    assert_eq!(
        fixer.requirements_in("text").into_owned(),
        Requirements::default()
    );
    assert_eq!(fixer.manifest().requires, [Capability::CompleteReferences]);
}
