#[test]
fn a_rule_reference_carries_its_requirement_and_examples() {
    let rule = lighthouse_test_support::bundled()
        .rule("design/prefer-method")
        .unwrap();
    let told = rule.references()[""].clone();

    assert_eq!(told.id, "design/prefer-method");
    assert_eq!(told.prompt, rule.requirement);
    assert!(!told.invalid.is_empty());
    assert!(!told.valid.is_empty());
    assert!(
        told.invalid
            .iter()
            .chain(&told.valid)
            .all(|s| !s.code.is_empty())
    );
}
