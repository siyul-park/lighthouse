use std::fmt;

use lighthouse_model::{ExampleScope, RunScope, TestScope, ucm::Applicability};
use schemars::{JsonSchema, Schema, SchemaGenerator, json_schema};
use serde::{Deserialize, Deserializer, Serialize};

/// Where a rule applies: what it is about, and which code its subjects
/// may be in. Generated, test and example code are told apart by the host (the
/// provider's marker, `.gitattributes`, the project's `generated` globs), and
/// the engine leaves the subjects out that the scope excludes before any
/// check runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    #[serde(deserialize_with = "scoped")]
    #[schemars(schema_with = "scoped_schema")]
    pub subject: SubjectKind,
    /// Generated code is a subject too. Default: it is not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) generated: bool,
    /// Which test code is a subject: `exclude` (the default), `include` or
    /// `only`.
    #[serde(default, skip_serializing_if = "TestScope::is_default")]
    pub(crate) tests: TestScope,
    /// Which example code is a subject, the code documentation shows:
    /// `include` (the default), `exclude` or `only`.
    #[serde(default, skip_serializing_if = "ExampleScope::is_default")]
    pub examples: ExampleScope,
}

impl Scope {
    /// A scope over `subject` that leaves out generated and test code.
    pub fn new(subject: SubjectKind) -> Self {
        Self {
            subject,
            generated: false,
            tests: TestScope::Exclude,
            examples: ExampleScope::Include,
        }
    }

    /// What code the subjects may be in.
    pub fn applicability(self) -> Applicability {
        Applicability {
            generated: self.generated,
            tests: self.tests,
            examples: self.examples,
            languages: None,
        }
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.subject.fmt(f)
    }
}

/// The kind of node something is about: what a rule's scope is over, what a
/// check selects and what an attribute is a field of. Each document allows
/// some of them.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum SubjectKind {
    File,
    Symbol,
    Function,
    Test,
    /// A comment of a file, with its text and position.
    Comment,
    /// A suppression directive of a comment (`lighthouse:disable ...`), one
    /// per rule it names: its `rule`, `reason`, whether it suppressed a
    /// finding (`used`) and the text and place of the directive. Judged after
    /// the other rules, so that what a directive suppressed is known.
    Directive,
    Module,
    Project,
    /// A place where code names a declaration: a call, a read, a write, a
    /// type or an import.
    Reference,
    /// A body event of a function (a panic, an `unwrap`, an error compared
    /// with `==`, ...): one finding per event, at the event. The event has
    /// its `kind`, `detail`, `span` and the function it is in (`function`).
    Event,
    /// A rule document of the project: its name, pack, labels and kind,
    /// and where it is written.
    Rule,
}

impl SubjectKind {
    /// What a rule's `scope.subject` can be.
    const SCOPED: [Self; 7] = [
        Self::Symbol,
        Self::File,
        Self::Module,
        Self::Reference,
        Self::Project,
        Self::Test,
        Self::Rule,
    ];
    /// What the `select` of a check can be: all but the project.
    const SELECTED: [Self; 10] = [
        Self::Symbol,
        Self::Function,
        Self::Reference,
        Self::Module,
        Self::File,
        Self::Test,
        Self::Comment,
        Self::Directive,
        Self::Event,
        Self::Rule,
    ];

    /// The spelling used in files and in messages.
    pub const fn name(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Symbol => "symbol",
            Self::Function => "function",
            Self::Test => "test",
            Self::Comment => "comment",
            Self::Directive => "directive",
            Self::Module => "module",
            Self::Project => "project",
            Self::Reference => "reference",
            Self::Event => "event",
            Self::Rule => "rule",
        }
    }

    /// Modules, rules and the project are judged once over the merged
    /// project; the rest once per file.
    pub fn scope(self) -> RunScope {
        match self {
            Self::Module | Self::Project | Self::Rule => RunScope::Project,
            _ => RunScope::File,
        }
    }

    /// Whether its nodes are symbols.
    pub fn is_symbol(self) -> bool {
        matches!(self, Self::Symbol | Self::Function | Self::Test)
    }

    /// Whether attributes of it are supported: the file and the symbols of
    /// one file, which attributes are built for.
    pub fn supported(self) -> bool {
        self == Self::File || self.is_symbol()
    }

    /// What a check of a rule about this looks at when it does not say: the
    /// same. A `project` rule has no such default.
    pub fn selectable(self) -> Option<Self> {
        (self != Self::Project).then_some(self)
    }

    /// Whether an attribute of this kind is a field of the nodes of `node`:
    /// the kind itself, and the kinds that are also symbols (a symbol
    /// attribute is a field of functions and tests, a function attribute of
    /// tests).
    pub(crate) fn covers(self, node: Self) -> bool {
        self == node
            || matches!(
                (self, node),
                (Self::Symbol, Self::Function | Self::Test) | (Self::Function, Self::Test)
            )
    }

    /// Whether one of the two covers the other: a field of each would be two
    /// fields of one node.
    pub(crate) fn overlaps(self, other: Self) -> bool {
        self.covers(other) || other.covers(self)
    }
}

impl fmt::Display for SubjectKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A `select` that may be left out.
pub(crate) fn selected<'de, D: Deserializer<'de>>(
    document: D,
) -> Result<Option<SubjectKind>, D::Error> {
    Option::<String>::deserialize(document)?
        .map(|name| named(&name, &SubjectKind::SELECTED))
        .transpose()
}

/// The schema of a `select` that may be left out.
pub(crate) fn selected_schema(generator: &mut SchemaGenerator) -> Schema {
    let kind = held_to(generator, &SubjectKind::SELECTED);
    json_schema!({ "anyOf": [kind, { "type": "null" }] })
}

fn scoped<'de, D: Deserializer<'de>>(document: D) -> Result<SubjectKind, D::Error> {
    named(&String::deserialize(document)?, &SubjectKind::SCOPED)
}

fn scoped_schema(generator: &mut SchemaGenerator) -> Schema {
    held_to(generator, &SubjectKind::SCOPED)
}

/// The kind among `allowed` that a document names.
fn named<E: serde::de::Error>(name: &str, allowed: &[SubjectKind]) -> Result<SubjectKind, E> {
    let found = allowed.iter().find(|kind| kind.name() == name);
    found.copied().ok_or_else(|| {
        let names: Vec<String> = allowed.iter().map(|kind| format!("`{kind}`")).collect();
        E::custom(format!(
            "unknown variant `{name}`, expected one of {}",
            names.join(", ")
        ))
    })
}

/// The schema of a kind, held to the `allowed` ones.
fn held_to(generator: &mut SchemaGenerator, allowed: &[SubjectKind]) -> Schema {
    let mut schema = generator.subschema_for::<SubjectKind>();
    schema.insert("enum".to_owned(), serde_json::json!(allowed));
    schema
}
