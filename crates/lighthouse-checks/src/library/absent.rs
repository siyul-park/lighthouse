//! The attributes a subject may not have: an attribute that is not available
//! for the language of a subject is absent on it, and an expression that
//! reads one finds no such key. That is no failure of the expression: what
//! reads an attribute a subject has not is not applicable to the subject.

use std::collections::BTreeSet;

use cel::ExecutionError;
use lighthouse_spec::{Anchor, Languages, Native};

/// What starts the key of the error a variable returns for the absence it
/// read: no attribute is named so.
const CARRIED: &str = "\u{0}absent:";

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

    /// Whether the native `field` is not observed in `language`.
    pub(crate) fn lacks(&self, field: &str, language: &str) -> bool {
        self.natives
            .iter()
            .any(|(name, languages)| name == field && !languages.includes(language))
    }

    /// The field the `error` of `program` finds missing, when it is one a
    /// subject of `language` has not: a declared attribute that is not
    /// available for the language, read of a node by `program` itself, or one
    /// that a variable it reads has already found missing.
    pub(crate) fn field(
        &self,
        error: &ExecutionError,
        language: &str,
        program: &cel::Program,
    ) -> Option<String> {
        if let Some(field) = self.carried(error) {
            return Some(field);
        }
        let ExecutionError::NoSuchKey(key) = error else {
            return None;
        };
        let key = key.as_str();
        let reads = lighthouse_spec::field_reads(program, &self.attributes);
        // A native is read of the `object` or of `request.file`; an attribute
        // also of a node the expression came to through another.
        let native = self
            .natives
            .iter()
            .any(|(field, languages)| field == key && !languages.includes(language))
            && reads.iter().any(|read| {
                read.field == key
                    && read.via.is_empty()
                    && matches!(
                        read.anchor,
                        Anchor::Object | Anchor::RequestFile | Anchor::RequestModule
                    )
            });
        let attribute = self.attributes.contains(key) && reads.iter().any(|read| read.field == key);
        (native || attribute).then(|| key.to_owned())
    }

    /// The field a variable that read what a language has not found missing,
    /// when `error` is the one reading it returns.
    pub(crate) fn carried(&self, error: &ExecutionError) -> Option<String> {
        match error {
            ExecutionError::NoSuchKey(key) => key.strip_prefix(CARRIED).map(str::to_owned),
            _ => None,
        }
    }

    /// The error that reading a variable returns when it reads what the
    /// language has not: `field`.
    pub(crate) fn carry(&self, field: &str) -> ExecutionError {
        ExecutionError::NoSuchKey(std::sync::Arc::new(format!("{CARRIED}{field}")))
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

    fn program(source: &str) -> cel::Program {
        cel::Program::compile(source).unwrap()
    }

    #[test]
    fn a_native_of_other_languages_is_absent_and_the_one_of_the_language_is_not() {
        let absent = absent();
        let read = program("object.blocks.size() > 0");
        assert_eq!(
            absent.field(&missing("blocks"), "rust", &read).as_deref(),
            Some("blocks")
        );
        assert_eq!(absent.field(&missing("blocks"), "go", &read), None);
    }

    #[test]
    fn an_attribute_a_subject_has_no_value_of_is_absent_in_every_language() {
        let read = program("request.file.depth > 1");
        assert_eq!(
            absent().field(&missing("depth"), "go", &read).as_deref(),
            Some("depth")
        );
    }

    #[test]
    fn a_key_the_program_does_not_read_of_a_node_is_a_failure() {
        let absent = absent();
        let literal = program("{'a': 1}.blocks > 0");
        assert_eq!(absent.field(&missing("blocks"), "rust", &literal), None);
        let typo = program("object.typo > 0");
        assert_eq!(absent.field(&missing("typo"), "rust", &typo), None);
        assert_eq!(
            absent.field(&ExecutionError::DivisionByZero(0.into()), "rust", &typo),
            None
        );
    }

    #[test]
    fn what_a_variable_carries_is_the_absence_it_found() {
        let absent = absent();
        let error = absent.carry("blocks");
        let any = program("1");
        assert_eq!(
            absent.field(&error, "rust", &any).as_deref(),
            Some("blocks")
        );
        assert_eq!(absent.carried(&missing("blocks")), None);
    }
}
