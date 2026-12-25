//! The attributes of one subject, as the value of a node of the graph: a tree that
//! encodes and hashes by its content, and the form the CEL runtime holds it
//! in, made once for the node and not for each judgment.

use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, OnceLock},
};

use cel::common::{
    types::{CelBool, CelDouble, CelInt, CelList, CelMap, CelMapKey, CelNull, CelString},
    value::Val,
};

use serde::{
    Deserialize, Serialize,
    de::value::{self, StrDeserializer},
};
use serde_json::Value;

use lighthouse_plugin::{Error, Reads};
use lighthouse_spec::SubjectKind;

use crate::eval::Var;

mod table;

/// The kind of the attributes of a subject, which [`lighthouse_plugin::Queries`]
/// answers by name.
pub(crate) const NATIVE: &str = "native";

/// The manifests of the language plugins this repository ships.
const SHIPPED: [(&str, &str); 2] = [
    (
        "lang-go",
        include_str!("../../../plugins/lang-go/lighthouse-plugin.toml"),
    ),
    (
        "lang-rust",
        include_str!("../../../plugins/lang-rust/lighthouse-plugin.toml"),
    ),
];

/// What a held attribute without a tree reads as.
const NOTHING: CelNull = CelNull;

/// The value of an attribute node: the tree, or none when the subject has no attribute
/// of this kind, and the tree in the form the runtime holds it, made when
/// first read.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Built {
    native: Option<Data>,
    #[serde(skip)]
    var: OnceLock<Option<Var>>,
}

/// What a rule's expression sees of a subject: a value of the language of
/// expressions, held as a tree.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) enum Data {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    List(Vec<Data>),
    Map(BTreeMap<String, Data>),
}

impl From<Value> for Data {
    /// Whole numbers are `int` however they were written, so that arithmetic
    /// between an attribute and a literal never meets a `uint`.
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(b),
            Value::Number(n) => n
                .as_i64()
                .map(Self::Int)
                .or_else(|| n.as_f64().map(Self::Float))
                .unwrap_or(Self::Null),
            Value::String(s) => Self::Text(s),
            Value::Array(items) => Self::List(items.into_iter().map(Self::from).collect()),
            Value::Object(map) => {
                Self::Map(map.into_iter().map(|(k, v)| (k, Self::from(v))).collect())
            }
        }
    }
}

impl Data {
    /// The tree as a variable of the CEL runtime.
    pub(crate) fn var(&self) -> Var {
        self.with([])
    }

    /// The tree as [`Data::var`] has it, a map with `fields` added.
    pub(crate) fn with<'d>(&'d self, fields: impl IntoIterator<Item = (&'d str, &'d Self)>) -> Var {
        match self {
            Self::Null => Box::new(CelNull),
            Self::Bool(b) => Box::new(CelBool::from(*b)),
            Self::Int(i) => Box::new(CelInt::from(*i)),
            Self::Float(f) => Box::new(CelDouble::from(*f)),
            Self::Text(s) => Box::new(CelString::from(s.clone())),
            Self::List(items) => Box::new(CelList::from(
                items.iter().map(Self::var).collect::<Vec<Var>>(),
            )),
            Self::Map(map) => Box::new(CelMap::from(
                map.iter()
                    .map(|(k, v)| (k.as_str(), v))
                    .chain(fields)
                    .map(|(k, v)| (CelMapKey::from(k.to_owned()), v.var()))
                    .collect::<HashMap<_, Var>>(),
            )),
        }
    }

    /// The value as the JSON the builder wrote it in.
    pub(crate) fn json(&self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(*b),
            Self::Int(i) => Value::from(*i),
            Self::Float(f) => serde_json::Number::from_f64(*f).map_or(Value::Null, Value::Number),
            Self::Text(s) => Value::String(s.clone()),
            Self::List(items) => Value::Array(items.iter().map(Self::json).collect()),
            Self::Map(map) => {
                Value::Object(map.iter().map(|(k, v)| (k.clone(), v.json())).collect())
            }
        }
    }
}

impl Built {
    /// The attribute of a subject, if it has one.
    pub(crate) fn of(native: Option<Data>) -> Self {
        Self {
            native,
            var: OnceLock::new(),
        }
    }

    /// The tree.
    pub(crate) fn native(&self) -> Option<&Data> {
        self.native.as_ref()
    }

    /// The attribute as a variable of the runtime, made when first read and held
    /// by the node: what judges it borrows it, and copies nothing.
    pub(crate) fn val(&self) -> Option<&dyn Val> {
        self.var
            .get_or_init(|| self.native.as_ref().map(Data::var))
            .as_deref()
    }
}

/// The attributes of the subjects of one kind in one file, by id, as one node of
/// the graph holds them.
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct Natives(Vec<(String, Built)>);

impl Natives {
    /// The attributes of subjects, which are put in order of their ids.
    pub(crate) fn of(mut subjects: Vec<(String, Built)>) -> Self {
        subjects.sort_by(|a, b| a.0.cmp(&b.0));
        Self(subjects)
    }

    /// The ids of the subjects, in order.
    pub(crate) fn ids(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(id, _)| id.as_str())
    }

    /// The place of the subject `id`, if the file has one.
    pub(crate) fn position(&self, id: &str) -> Option<usize> {
        self.0.binary_search_by(|(at, _)| at.as_str().cmp(id)).ok()
    }

    /// The attributes of the subject at `place`.
    pub(crate) fn at(&self, place: usize) -> Option<&Built> {
        self.0.get(place).map(|(_, built)| built)
    }

    /// The attributes of the subject `id`.
    #[cfg(test)]
    pub(crate) fn get(&self, id: &str) -> Option<&Built> {
        self.at(self.position(id)?)
    }
}

/// What a judgment reads as its selected value: one it made, or the attributes of
/// a subject a node of the graph holds.
pub(crate) enum Selected {
    Made(Var),
    Held(Arc<Natives>, usize),
}

impl Selected {
    /// The value, as the runtime reads it.
    pub(crate) fn val(&self) -> &dyn Val {
        match self {
            Self::Made(var) => var.as_ref(),
            Self::Held(natives, place) => {
                natives.at(*place).and_then(Built::val).unwrap_or(&NOTHING)
            }
        }
    }
}

impl From<Var> for Selected {
    fn from(var: Var) -> Self {
        Self::Made(var)
    }
}

/// What of a plugin's manifest declares natives.
#[derive(Deserialize)]
struct Declared {
    spec: DeclaredSpec,
}

#[derive(Deserialize)]
struct DeclaredSpec {
    #[serde(default)]
    attributes: Vec<lighthouse_spec::NativeSpec>,
    #[serde(default)]
    provides: DeclaredProvides,
}

#[derive(Default, Deserialize)]
struct DeclaredProvides {
    #[serde(default)]
    languages: Vec<String>,
}

/// The key of the attribute of the subject `id` of the kind `subject`.
pub(crate) fn subject_key(subject: &str, id: &str) -> String {
    format!("{subject}\0{id}")
}

/// The kind and the id a [`subject_key`] names; none when `key` is no such
/// key.
pub(crate) fn subject_of(key: &str) -> Option<(&str, &str)> {
    key.split_once('\0')
}

/// The key of the attributes of the subjects of the kind `kind` in the file `file`
/// for what the rules of the class `class` read: see [`class_of`].
pub(crate) fn attribute_key(kind: SubjectKind, class: &str, file: &str) -> String {
    subject_key(kind.name(), &format!("{class}\0{file}"))
}

/// The kind, the class and the file an [`attribute_key`] names.
pub(crate) fn attribute_of(key: &str) -> Result<(SubjectKind, &str, &str), Error> {
    let mut parts = key.splitn(3, '\0');
    let kind = kind_of(parts.next().unwrap_or_default())?;
    Ok((
        kind,
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    ))
}

/// The kind a name names: how a kind of subject is written in a key and said
/// to the engine.
pub(crate) fn kind_of(name: &str) -> Result<SubjectKind, Error> {
    SubjectKind::deserialize(StrDeserializer::<value::Error>::new(name))
        .map_err(|e| Error::Failed(format!("`{name}` is no kind of subject: {e}")))
}

/// The name of what rules read of a kind of subject: rules that read the same
/// are of one class and share the attributes they are made of, and a rule reads
/// the same fields whatever the other rules read.
pub(crate) fn class_of(reads: &Reads) -> String {
    let bytes = serde_json::to_vec(reads).unwrap_or_default();
    blake3::hash(&bytes).to_hex()[..16].to_owned()
}

/// The class the subjects of the kind `kind` are pulled under by a rule of the
/// class `class`: the comments of a file are the same for every rule.
pub(crate) fn class_for(kind: SubjectKind, class: &str) -> &str {
    if kind == SubjectKind::Comment {
        ""
    } else {
        class
    }
}

/// The natives of the host and of the language plugins that ship with it: the
/// manifests of those plugins declare theirs, which are known here without
/// starting a provider.
pub(crate) fn host() -> Vec<lighthouse_spec::Native> {
    let mut natives = table::natives();
    natives.extend(shipped());
    natives
}

fn shipped() -> Vec<lighthouse_spec::Native> {
    SHIPPED
        .iter()
        .flat_map(|(plugin, text)| {
            let declared: Declared =
                toml::from_str(text).unwrap_or_else(|e| panic!("{plugin}: manifest: {e}"));
            lighthouse_spec::NativeSpec::natives(
                &declared.spec.attributes,
                plugin,
                &declared.spec.provides.languages,
            )
            .unwrap_or_else(|e| panic!("{e}"))
        })
        .collect()
}

#[cfg(test)]
mod tests;
