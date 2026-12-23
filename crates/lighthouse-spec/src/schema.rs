//! What a value of a native is, from its JSON Schema: a node of a subject, an
//! object with listed fields, or something the schema says nothing more of.

use serde::{
    Deserialize,
    de::value::{self, StrDeserializer},
};
use serde_json::Value;

use crate::SubjectKind;

/// What a value read through natives is: a node of a subject, an object whose
/// fields its schema lists (with the name of that value), or something whose
/// fields nothing declares.
pub(crate) enum Shape<'a> {
    Node(SubjectKind),
    Fields(&'a Value, String),
    Unknown,
}

/// What a value of `schema` is: the node of a `$ref` to the schema of a
/// subject, an object with `properties`, and for a list or a value that may be
/// null the shape of its items or of what it is when it is not null.
pub(crate) fn shape_of(schema: &Value, label: String) -> Shape<'_> {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        return reference
            .strip_prefix("#/$defs/")
            .and_then(|name| {
                SubjectKind::deserialize(StrDeserializer::<value::Error>::new(name)).ok()
            })
            .map_or(Shape::Unknown, Shape::Node);
    }
    if let Some(alternatives) = schema.get("oneOf").and_then(Value::as_array) {
        return alternatives
            .iter()
            .find(|a| a.get("type").and_then(Value::as_str) != Some("null"))
            .map_or(Shape::Unknown, |a| shape_of(a, label));
    }
    if schema.get("type").and_then(Value::as_str) == Some("array") {
        return schema
            .get("items")
            .map_or(Shape::Unknown, |items| shape_of(items, label));
    }
    if schema.get("properties").is_some() {
        return Shape::Fields(schema, label);
    }
    Shape::Unknown
}
