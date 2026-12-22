//! The form of a name a rule author defines and CEL reads: a `variables` name,
//! an attribute `field` and a params key.

/// The rule, as the generated schema states it in `pattern`: snake_case
/// words, none of them all digits (`step_1` names a stage by its number).
pub(crate) const SNAKE_CASE: &str = r"^[a-z][a-z0-9]*(_(?![0-9]+(_|$))[a-z0-9]+)*$";

/// What is wrong with `name`, or `None` when it is a snake_case name: lower-case
/// words of letters and digits joined by single underscores, starting with a
/// letter, and no word made only of digits.
pub(crate) fn problem(name: &str) -> Option<String> {
    let mut words = name.split('_');
    let first = words.next().unwrap_or_default();
    let word = |w: &str| {
        !w.is_empty()
            && w.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    };
    let valid = word(first)
        && first.starts_with(|c: char| c.is_ascii_lowercase())
        && words.all(|w| word(w) && !w.chars().all(|c| c.is_ascii_digit()));
    (!valid).then(|| {
        format!("`{name}` is not snake_case words, none of them only digits ({SNAKE_CASE})")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AttributeSpec, OptionsSchema, Variable};

    const ACCEPTED: [&str; 7] = [
        "a",
        "max_words",
        "utf8",
        "sha256",
        "case_style",
        "x1_y2",
        "ids",
    ];
    const REFUSED: [&str; 10] = [
        "", "Max", "maxWords", "_a", "a_", "a__b", "1a", "step_1", "ids_2", "a_b-c",
    ];

    fn schema<T: schemars::JsonSchema>() -> String {
        serde_json::to_string(&schemars::schema_for!(T)).unwrap()
    }

    #[test]
    fn accepts_snake_case_words() {
        for name in ACCEPTED {
            assert_eq!(problem(name), None, "{name}");
        }
    }

    #[test]
    fn refuses_other_forms_and_numbered_stages() {
        for name in REFUSED {
            assert!(problem(name).is_some(), "{name}");
        }
    }

    #[test]
    fn generated_schemas_state_the_rule() {
        let quoted = serde_json::to_string(SNAKE_CASE).unwrap();
        assert!(schema::<Variable>().contains(&quoted));
        assert!(schema::<AttributeSpec>().contains(&quoted));
        assert!(
            schema::<OptionsSchema>()
                .contains(&format!("\"propertyNames\":{{\"pattern\":{quoted}"))
        );
    }
}
