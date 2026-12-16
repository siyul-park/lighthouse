//! The attributes a subject may not have: an attribute that is not available
//! for the language of a subject is absent on it, and an expression that
//! reads one finds no such key. That is no failure of the expression: what
//! reads an attribute a subject has not is not applicable to the subject.

use std::collections::BTreeSet;

use cel::ExecutionError;
use lighthouse_spec::{Languages, Native};

/// The fields an expression may find missing because of the language of the
/// subject it reads.
#[derive(Debug, Default)]
pub(crate) struct Absent {
    /// The natives observed in some languages only, by field.
    natives: Vec<(String, Languages)>,
    /// The attributes the expressions read: one a subject has no value of is
    /// absent, for its language has no block for it, or it reads one that is.
    attributes: BTreeSet<String>,
}

impl Absent {
    /// What `natives` and the `attributes` an expression reads leave absent
    /// by language.
    pub(crate) fn new(natives: &[Native], attributes: BTreeSet<String>) -> Self {
        Self {
            natives: natives
                .iter()
                .filter(|native| matches!(native.languages, Languages::Only(_)))
                .map(|native| (native.field.clone(), native.languages.clone()))
                .collect(),
            attributes,
        }
    }

    /// The field `error` finds missing, when it is one a subject of `language`
    /// has not: a declared attribute that is not available for the language.
    pub(crate) fn field(&self, error: &ExecutionError, language: &str) -> Option<String> {
        let ExecutionError::NoSuchKey(key) = error else {
            return None;
        };
        let key = key.as_str();
        let unavailable = self.attributes.contains(key)
            || self
                .natives
                .iter()
                .any(|(field, languages)| field == key && !languages.includes(language));
        unavailable.then(|| key.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;

    fn absent() -> Absent {
        Absent {
            natives: vec![(
                "blocks".to_owned(),
                Languages::Only(BTreeSet::from(["go".to_owned()])),
            )],
            attributes: BTreeSet::from(["depth".to_owned()]),
        }
    }

    fn missing(key: &str) -> ExecutionError {
        ExecutionError::NoSuchKey(Arc::new(key.to_owned()))
    }

    #[test]
    fn a_native_of_other_languages_is_absent_and_the_one_of_the_language_is_not() {
        let absent = absent();
        assert_eq!(
            absent.field(&missing("blocks"), "rust").as_deref(),
            Some("blocks")
        );
        assert_eq!(absent.field(&missing("blocks"), "go"), None);
    }

    #[test]
    fn an_attribute_a_subject_has_no_value_of_is_absent_in_every_language() {
        assert_eq!(
            absent().field(&missing("depth"), "go").as_deref(),
            Some("depth")
        );
    }

    #[test]
    fn an_undeclared_key_and_any_other_error_are_failures() {
        let absent = absent();
        assert_eq!(absent.field(&missing("typo"), "rust"), None);
        assert_eq!(
            absent.field(&ExecutionError::DivisionByZero(0.into()), "rust"),
            None
        );
    }
}
