use lighthouse_model::Incomplete;

#[test]
fn message_names_the_rule_of_an_incomplete_part_once() {
    let part = Incomplete::new(None, "no answer");
    assert_eq!(part.message(), "no answer");

    let owned = Incomplete {
        rule: Some("local/note".to_owned()),
        ..part
    };

    assert_eq!(owned.message(), "local/note: no answer");
}
