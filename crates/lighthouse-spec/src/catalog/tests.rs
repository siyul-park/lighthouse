//! What a catalog that is loaded without validation is held to when asked.

use super::*;

/// The pack `p` with the checked rule `p/a`, whose check reports where
/// `condition` is true, read as the bundled catalog is: validated by nothing.
fn unvalidated(condition: &str) -> Catalog {
    let pack = "apiVersion: lighthouse/v1alpha1
kind: Pack
metadata: { name: p }
spec:
  title: P
  intro: x
  sections: [{ name: s, title: S, intro: x, rules: [a] }]
";
    let rule = format!(
        "apiVersion: lighthouse/v1alpha1
kind: Rule
metadata: {{ name: p/a }}
spec:
  title: A
  context: i
  scope: {{ subject: file }}
  requirement: A MUST b.
  severity: error
  check:
    type: cel
    select: file
    where: \"{condition}\"
    message: m
  examples:
    - name: bad
      language: go
      kind: invalid
      files: [{{ path: a.go, body: x }}]
      expect: [{{ line: 1 }}]
    - name: good
      language: go
      kind: valid
      files: [{{ path: a.go, body: y }}]
"
    );
    let files = Files::from([
        ("p/pack.yaml".to_owned(), pack.to_owned()),
        ("p/s/a.yaml".to_owned(), rule),
    ]);
    let cel = Env::standard().unwrap();
    Catalog::default()
        .assembled(files, alone)
        .and_then(|catalog| catalog.sealed(Some(&cel), |_| Ok(())))
        .unwrap()
}

#[test]
fn a_rule_asked_for_is_held_to_what_a_load_requires() {
    let refused = unvalidated("'x'.matches('x')");
    let valid = unvalidated("true");

    let why = refused.validate(refused.rule("p/a").unwrap()).unwrap_err();

    assert!(
        why.to_string()
            .contains("`matches` is not a function of rules"),
        "{why}"
    );
    assert!(valid.validate(valid.rule("p/a").unwrap()).is_ok());
}
