use lighthouse_model::Spec;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Rule;

/// The spec of the `Pack` kind: an ordered set of sections, each an ordered
/// list of rules. A rule belongs to the pack its id names (its
/// `<pack>/` prefix) and to the section of this list that names it.

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct PackSpec {
    pub(crate) title: String,
    pub(crate) intro: String,
    pub(crate) sections: Vec<SectionSpec>,
}

impl Spec for PackSpec {
    const KIND: &'static str = "Pack";
}

/// A section of a pack, listing its rules by name inside the pack.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct SectionSpec {
    /// Kebab-case name of the section inside the pack.
    pub(crate) name: String,

    pub(crate) title: String,
    pub(crate) intro: String,
    /// Names of the rules, without the pack prefix, in reading order.
    pub(crate) rules: Vec<String>,
}

/// An ordered set of sections; the pack id is the prefix of its rule ids.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Pack {
    pub id: String,
    pub title: String,
    pub intro: String,
    pub sections: Vec<Section>,
}

/// An ordered group of rules within a pack.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Section {
    pub id: String,
    pub title: String,
    pub intro: String,
    pub rules: Vec<Rule>,
}
