use lighthouse_plugin::{Error, FAIL_AT, fails};

#[test]
fn a_probability_fails_a_subject_only_at_or_above_the_threshold() {
    assert_eq!(fails(0.95), Some(0.95));
    assert_eq!(fails(FAIL_AT), Some(FAIL_AT));
    assert_eq!(fails(0.5), None);
    assert_eq!(fails(0.02), None, "no lower bound clears a subject");
}

#[test]
fn a_model_failure_names_the_model() {
    assert_eq!(
        Error::model("local", "does not train").to_string(),
        "model `local`: does not train"
    );
}
