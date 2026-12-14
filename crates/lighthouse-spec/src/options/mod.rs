//! The options of a rule, declared as a JSON Schema object: one property
//! per option with its `type`, `default` and `description`. Rules read their
//! defaults from here, not from code.

use std::{collections::BTreeMap, fmt, ops::Deref};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

mod shape;

/// The option of a rule that reports several kinds: a list whose items
/// are one of the declared kinds, of which the default switches some on.
pub(crate) const KINDS: &str = "kinds";

pub use shape::{LIMIT_ROLES, Shape, limit, merge};

/// The JSON type the values of an option must have; `number` accepts any
/// number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum OptionType {
    Integer,
    Number,
    Boolean,
    String,
    Array,
    Object,
}

impl OptionType {
    pub(crate) fn accepts(self, value: &Value) -> bool {
        match self {
            Self::Integer => value.is_i64() || value.is_u64(),
            Self::Number => value.is_number(),
            Self::Boolean => value.is_boolean(),
            Self::String => value.is_string(),
            Self::Array => value.is_array(),
            Self::Object => value.is_object(),
        }
    }
}

impl fmt::Display for OptionType {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Integer => "an integer",
            Self::Number => "a number",
            Self::Boolean => "a boolean",
            Self::String => "a string",
            Self::Array => "a list",
            Self::Object => "an object",
        })
    }
}

/// A JSON Schema object that declares the options of a rule. Keys not
/// declared are refused: `additionalProperties` is `false`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OptionsSchema {
    #[serde(default)]
    #[schemars(extend("propertyNames" = {"pattern": "^[a-z][a-z0-9]*(_(?![0-9]+(_|$))[a-z0-9]+)*$"}))]
    pub properties: BTreeMap<String, OptionSchema>,
    #[serde(default)]
    pub additional_properties: bool,
}

impl OptionsSchema {
    /// A schema over `properties` that refuses any other key.
    pub fn new(properties: BTreeMap<String, OptionSchema>) -> Self {
        Self {
            properties,
            additional_properties: false,
        }
    }
}

/// One tunable value: its shape, default and description. The shape's keys
/// sit beside `default` and `description`; a key that is none of them is
/// refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "Map<String, Value>")]
pub struct OptionSchema {
    #[serde(flatten)]
    pub shape: Shape,
    pub default: Value,
    pub description: String,
    #[serde(default, rename = "strictDefault")]
    pub strict_default: bool,
}

impl OptionSchema {
    /// An option of one type.
    pub fn new(kind: OptionType, default: Value, description: impl Into<String>) -> Self {
        Self {
            shape: Shape::of(kind),
            default,
            description: description.into(),
            strict_default: false,
        }
    }
}

impl TryFrom<Map<String, Value>> for OptionSchema {
    type Error = String;

    fn try_from(mut keys: Map<String, Value>) -> Result<Self, String> {
        let mut take = |name: &str| keys.remove(name).ok_or(format!("missing field `{name}`"));
        let default = take("default")?;
        let description = take("description")?
            .as_str()
            .map(str::to_owned)
            .ok_or("`description` must be a string")?;
        let strict_default = match keys.remove("strictDefault") {
            None => false,
            Some(Value::Bool(value)) => value,
            Some(_) => return Err("`strictDefault` must be a boolean".to_owned()),
        };
        let shape = Shape::deserialize(Value::Object(keys)).map_err(|e| e.to_string())?;
        Ok(Self {
            shape,
            default,
            description,
            strict_default,
        })
    }
}

impl Deref for OptionSchema {
    type Target = Shape;

    fn deref(&self) -> &Shape {
        &self.shape
    }
}

/// Defaults filled in and `configured` keys checked against `schema`; `own`
/// (the values a language sets) is put over the defaults, and `configured`
/// over both.
pub(crate) fn resolve(
    id: &str,
    schema: &OptionsSchema,
    own: Option<&Map<String, Value>>,
    configured: &Map<String, Value>,
) -> Result<Map<String, Value>, crate::Error> {
    for (key, value) in configured {
        let property = schema
            .properties
            .get(key)
            .ok_or_else(|| crate::Error::invalid(id, format!("unknown option `{key}`")))?;
        property
            .check(value, &format!("option `{key}`"))
            .map_err(|problem| crate::Error::invalid(id, problem))?;
    }
    let mut resolved = Map::new();
    for (key, property) in &schema.properties {
        let stack = [
            own.and_then(|options| options.get(key)),
            configured.get(key),
        ];
        let value = stack
            .into_iter()
            .flatten()
            .fold(property.default.clone(), |base, over| merge(&base, over));
        resolved.insert(key.clone(), value);
    }
    Ok(resolved)
}

/// What `schema` and the values the `languages` set contribute to a meaning:
/// each option's type and default, the alternatives or named shape a plain type
/// does not say, and what each language sets.
pub(crate) fn content<'a>(
    schema: Option<&OptionsSchema>,
    languages: impl IntoIterator<Item = (&'a String, &'a Map<String, Value>)>,
) -> Value {
    let properties: Map<String, Value> = schema
        .into_iter()
        .flat_map(|schema| &schema.properties)
        .map(|(name, property)| {
            let mut content =
                serde_json::json!({ "type": property.kind, "default": property.default });
            if !property.one_of.is_empty() || property.reference.is_some() {
                content["shape"] = serde_json::json!(property.shape);
            }
            (name.clone(), content)
        })
        .collect();
    let languages: Map<String, Value> = languages
        .into_iter()
        .filter(|(_, params)| !params.is_empty())
        .map(|(id, params)| (id.clone(), Value::Object(params.clone())))
        .collect();
    serde_json::json!({ "properties": properties, "languages": languages })
}
