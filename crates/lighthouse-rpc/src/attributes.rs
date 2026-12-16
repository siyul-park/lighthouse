//! What a provider states of a file is what its manifest declares: each
//! value is checked against the schema of the native it names.

use std::collections::BTreeMap;

use jsonschema::Validator;
use lighthouse_spec::NativeSpec;
use serde_json::Value;

/// The validators of the natives a plugin declares for files, by field.
pub(crate) struct Attributes(BTreeMap<String, Validator>);

impl Attributes {
    /// The validators of `declared`; fails when a schema does not compile.
    pub(crate) fn of(declared: &[NativeSpec]) -> Result<Self, String> {
        declared
            .iter()
            .filter(|native| native.subject == lighthouse_spec::AttributeSubject::File)
            .map(|native| {
                jsonschema::validator_for(&native.schema)
                    .map(|validator| (native.field.clone(), validator))
                    .map_err(|e| format!("attribute `{}`: schema: {e}", native.field))
            })
            .collect::<Result<_, _>>()
            .map(Self)
    }

    /// Whether every value of `attributes` is declared and has its shape.
    pub(crate) fn check(&self, attributes: &BTreeMap<String, Value>) -> Result<(), String> {
        for (name, value) in attributes {
            let Some(validator) = self.0.get(name) else {
                return Err(format!(
                    "file attribute `{name}` is not declared in the manifest of the plugin"
                ));
            };
            if let Err(error) = validator.validate(value) {
                return Err(format!("file attribute `{name}`: {error}"));
            }
        }
        Ok(())
    }
}
