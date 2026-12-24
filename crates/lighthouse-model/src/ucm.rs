pub use methods::{At, Implemented, Methods, Pending, Provided, Required, Settled};
pub use slice::{
    Incoming, Listed, Relations, Resolved, Reverse, Sites, Slice, Tie, collisions, declared,
};
use std::{
    collections::BTreeMap,
    ops::{Deref, Range},
    path::{Path, PathBuf},
    sync::Arc,
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

mod applicability;
mod edit;
mod function;
mod kinds;
mod load_order;
mod markers;
mod merge;
mod methods;
mod model;
mod qualify;
mod requirement;
mod slice;
mod table;
mod view;

pub use applicability::Applicability;
pub use edit::{Anchor, EditOp, FixOutcome, Owner};
pub use function::{Event, EventKind, FunctionSummary, Signature, TypeRef};
pub use kinds::{
    COLLISIONS, DECLARATIONS, DUPLICATED, HOST, Host, IMPLEMENTS, INCOMING, MARKERS, MEMBERS,
    NOTICES, ORDERED_BY, PATHS, PAYLOAD, PROJECT, Payload, REGIONS_UNIT, RESOLVED, SETTLED, SLICE,
    key, register, stated_files,
};
pub(crate) use kinds::{FUNCTIONS, HOME, MODULE_TESTS, MODULES, PLACES, REFERENCES_IN, SITES};
pub use load_order::{LoadNeed, LoadPoint, load_needs};
pub use markers::Markers;
pub(crate) use model::Boxed;
pub use model::CodeModel;

use crate::{Document, Span};
use merge::{resolve_all, settle, sites_of, sorted_union};
pub use requirement::{Requirement, Requirements, Unmet};
pub use table::{Declarations, Entry, Table};
pub use view::{Held, View};

/// The name of the function that stands for the statements a module runs when
/// it loads. A provider declares it so that the uses those statements make have
/// an owner; it is no declaration to place, and no comment documents it.
pub const MODULE_BODY: &str = "<module>";

/// Provider feature that rules may require.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "kebab-case")]
pub enum Capability {
    SemanticReferences,
    /// Every call written with a name is a reference, whoever declares what it
    /// calls: a rule about calls to the standard library or to a dependency
    /// reads them. A rule that requires it is not applicable to a language without it,
    /// with a notice.
    Calls,
    /// Symbols carry an [`Symbol::extent`]: the full declaration range.
    Extent,
    /// Every reference to a symbol is stated: signatures, fields and
    /// receivers included, so a rename cannot miss one.
    CompleteReferences,
    /// The provider analyzes the `overlays` of an index request instead of the
    /// files on disk; a fix needs it to verify an edit before writing it.
    Overlays,
    /// The provider reads the source of the files of its language, so that a
    /// file is judged by what it holds.
    SourceAst,
    /// The language declares its comment syntax. The host derives it from the
    /// declaration; a provider does not list it.
    Comments,
}

vocabulary!(Capability, "capability" {
    SemanticReferences => "semantic-references",
    Calls => "calls",
    Extent => "extent",
    CompleteReferences => "complete-references",
    Overlays => "overlays",
    SourceAst => "source-ast",
    Comments => "comments",
});

vocabulary!(SymbolKind, "symbol kind" {
    Function => "function",
    Method => "method",
    Type => "type",
    Field => "field",
    Variant => "variant",
    Const => "const",
    Var => "var",
    Interface => "interface",
    Test => "test",
});

vocabulary!(ReferenceKind, "reference kind" {
    Call => "call",
    Read => "read",
    Write => "write",
    Type => "type",
    Import => "import",
});

/// A construct and the number of enclosing nesting constructs (including
/// nested functions) around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Flow {
    pub kind: FlowKind,
    pub nesting: u32,
    /// `Switch`: arms other than the default arm.
    #[serde(default)]
    pub arms: u32,
    /// `Logic`: operators in the run.
    #[serde(default)]
    pub operators: u32,
    /// `Switch`: every arm, default included, is a single return.
    #[serde(default)]
    pub returning: bool,
    /// `If`, `ElseIf` without `else` and with one statement: what it is.
    #[serde(default)]
    pub then: Option<Then>,
    /// What a `then` calls or throws, spelled as a reference's target.
    #[serde(default)]
    pub to: Option<String>,
    /// `If`, `ElseIf`: set when the condition tests a value as it stands.
    #[serde(default)]
    pub condition: Option<Condition>,
}

/// What raises or leaves a branch, or calls in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Then {
    Return,
    Break,
    Continue,
    Goto,
    Throw,
    Call,
}

/// How a condition that does not only compare or negate tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Condition {
    Value,
}

impl Flow {
    /// A construct with no arms, operators, returning arms or branch; set those directly.
    pub fn new(kind: FlowKind, nesting: u32) -> Self {
        Self {
            kind,
            nesting,
            arms: 0,
            operators: 0,
            returning: false,
            then: None,
            to: None,
            condition: None,
        }
    }
}

/// Normalized control-flow construct, shared by every language. Providers map
/// their syntax onto these kinds; rules never see language syntax.
///
/// Mapping guidance for providers:
/// - conditional expression (`?:`, `x if c else y`): `If`; `elif`/`else if`:
///   `ElseIf`; `else`, also `for ... else` and `while ... else`: `Else`.
/// - `switch`, `match`, `select`: one `Switch` whose `arms` counts the arms
///   that are not the default or wildcard arm.
/// - every loop form, comprehension generators included: `Loop`; a
///   comprehension filter `if`: `If`.
/// - `catch`/`except`/`rescue` handler: one `Catch` each; `try` and `finally`
///   emit nothing.
/// - `goto` and labeled `break`/`continue`: `Jump`.
/// - a run of like `&&`/`||`/`and`/`or` operators: one `Logic` whose
///   `operators` counts the operators in the run; `??` and `?.` emit nothing.
/// - a direct call to the enclosing function: `Recursion`.
/// - an assert statement: `Assert`.
/// - nested functions, lambdas and closures emit nothing but raise the
///   nesting of what they contain.
///
/// Cyclomatic complexity is `1 + ifs + else-ifs + loops + catches + switch
/// arms + logic operators`; cognitive complexity follows Campbell 2018.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FlowKind {
    If,
    ElseIf,
    Else,
    Switch,
    Loop,
    Catch,
    Jump,
    Logic,
    Recursion,
    Assert,
}

/// All fragments merged: sorted, symbols deduplicated, reference targets resolved.
///
/// A symbol id declared in several files (build variants, for instance) keeps
/// the first declaration in file order; the rest are dropped and reported by
/// [`Project::notices`], as are targets that stayed ambiguous.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Project {
    inner: Arc<Merged>,
    #[serde(skip)]
    documents: Vec<Document>,
}

/// What a merge made, shared by the copies of a project.
#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Merged {
    all: Fragment,
    index: Index,
    notices: Vec<String>,
}

/// UCM contribution of one indexed file; ids are project-stable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fragment {
    pub files: Vec<File>,
    pub modules: Vec<Module>,
    pub symbols: Vec<Symbol>,
    /// Where each symbol is and what it says, one per symbol.
    #[serde(default)]
    pub places: Vec<Place>,
    pub references: Vec<Reference>,
    pub functions: Vec<FunctionSummary>,
    #[serde(default)]
    pub comments: Vec<Comment>,
}

/// A project file; `path` is its project-relative identity.
/// `generated` and `test` are the provider's classification, never inferred here.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct File {
    pub path: PathBuf,
    pub language: String,
    pub generated: bool,
    pub test: bool,
    /// The stem of the file as its provider states it: its name without the
    /// extension and what its language reads as no part of the name.
    #[serde(default)]
    pub stem: Option<String>,
    /// The provider read the file from its source alone, as it does a test
    /// file the build context excludes: its tests count for what their names
    /// say, and no rule judges it.
    #[serde(default)]
    pub syntactic: bool,
    /// The host states it from the language manifest: the language evaluates
    /// its declarations in the order they are written, so that a name must be
    /// bound above the code that uses it as the module loads.
    #[serde(default)]
    pub ordered: bool,
    /// The languages of the regions the host routed to other providers, each
    /// with whether the region is example code.
    #[serde(default)]
    pub regions: Vec<Region>,
    /// The language of the code of a file that is no code of its own language
    /// (a host document whose code is embedded); the language of the file
    /// otherwise.
    #[serde(default)]
    pub analysis_language: Option<String>,
    /// What the provider says of the file besides that, by name, as the
    /// natives its manifest declares: the edition of the crate a Rust file is
    /// in, say. A program names one as `{{ request.file.<name> }}`.
    #[serde(default, with = "attribute_text")]
    pub attributes: BTreeMap<String, serde_json::Value>,
}

/// A region of a host file the host routed to another provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Region {
    pub language: String,
    /// Whether the region is example code.
    pub example: bool,
}

/// The values of a file's attributes as JSON text, so that a format that does
/// not describe itself (the graph's) can hold them.
mod attribute_text {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};
    use serde_json::Value;

    pub(crate) fn serialize<S: Serializer>(
        attributes: &BTreeMap<String, Value>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        attributes
            .iter()
            .map(|(name, value)| (name, value.to_string()))
            .collect::<BTreeMap<_, _>>()
            .serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, Value>, D::Error> {
        BTreeMap::<String, String>::deserialize(deserializer)?
            .into_iter()
            .map(|(name, text)| {
                serde_json::from_str(&text)
                    .map(|value| (name, value))
                    .map_err(D::Error::custom)
            })
            .collect()
    }
}

impl File {
    /// Language whose rules and conventions apply to this file. For embedded
    /// code it is the analyzed language; otherwise it is the host language.
    pub fn analysis_language(&self) -> &str {
        self.analysis_language.as_deref().unwrap_or(&self.language)
    }

    /// Whether the language of the file evaluates its declarations in the order
    /// they are written, so that a name must be bound above the code that uses
    /// it as the module loads. The host states it from the language manifest.
    pub fn is_ordered(&self) -> bool {
        self.ordered
    }

    /// Whether the provider read the file from its source alone, as it does a
    /// test file the build context excludes: its tests count for what their
    /// names say, and no rule judges it.
    pub fn is_syntactic(&self) -> bool {
        self.syntactic
    }

    /// Whether the file is a host whose regions are all example code.
    pub fn is_example(&self) -> bool {
        !self.regions.is_empty() && self.regions.iter().all(|region| region.example)
    }

    /// The languages of the regions the host routed to other providers, each
    /// with whether the region is example code.
    pub fn regions(&self) -> impl Iterator<Item = (&str, bool)> {
        self.regions
            .iter()
            .map(|region| (region.language.as_str(), region.example))
    }

    /// The attribute `name` as the text a command line carries: a string as it
    /// is, any other value as JSON; the stem of the file by its name too.
    pub fn attribute_text(&self, name: &str) -> Option<String> {
        if name == "stem" {
            return self.stem.clone();
        }
        Some(text_of(self.attributes.get(name)?))
    }
}

/// Package, directory or namespace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Module {
    pub path: String,
    /// Name the language gives the module, such as a Go package name.
    #[serde(default)]
    pub name: Option<String>,
    /// The module whose public surface this one tests from outside.
    #[serde(default)]
    pub test_of: Option<String>,
    /// The language of the regions of a host file that declare the module,
    /// stated by the host that routed them; `None` for a module of a file of
    /// its own.
    #[serde(default)]
    pub language: Option<String>,
    /// The module is declared by example code: what documentation shows, not
    /// part of the project. Its calls and references are sites of use, and
    /// nothing is used, owned or tested because of them.
    #[serde(default)]
    pub example: bool,
}

/// A named declaration. `id` is project-unique; `owner` is the declaring type
/// or interface of a member, `None` at module level.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub id: SymbolId,
    pub kind: SymbolKind,
    pub visibility: Visibility,
    pub owner: Option<SymbolId>,
    pub file: PathBuf,
    pub name: String,
    /// A field a caller may leave out (an `Option`, a collection, a pointer).
    #[serde(default)]
    pub optional: bool,
    /// The type of a field.
    #[serde(default)]
    pub type_ref: Option<TypeRef>,
    /// A field that embeds its type.
    #[serde(default)]
    pub embedded: bool,
    /// A method of a trait impl: its signature is not its own to choose.
    #[serde(default)]
    pub implementation: bool,
    /// What it implements: for a type the interfaces it declares or satisfies,
    /// for a method the method of a project trait. Resolved against the
    /// project's symbols like the target of a reference.
    #[serde(default)]
    pub implements: Vec<Target>,
}

/// Where a symbol is and what it says: what moves with every edit above it or
/// inside it, apart from the shape of the declaration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub symbol: SymbolId,
    pub span: Span,
    /// The whole declaration, from its first leading doc comment, attribute or
    /// annotation to its last token, `None` when the provider does not report
    /// it (capability `extent`). It is what moving or deleting the declaration
    /// takes along.
    #[serde(default)]
    pub extent: Option<Span>,
    /// The body of a function, method or test, delimiters included, as the
    /// parser states it.
    #[serde(default)]
    pub body: Option<Span>,
    pub doc: Option<String>,
}

impl Place {
    /// The place of `symbol` at `span`, with no extent and no doc; set those
    /// with struct update.
    pub fn new(symbol: SymbolId, span: Span) -> Self {
        Self {
            symbol,
            span,
            extent: None,
            body: None,
            doc: None,
        }
    }

    /// The declaration as a whole: its extent where the provider reports one,
    /// else its span.
    pub fn whole(&self) -> Span {
        self.extent.unwrap_or(self.span)
    }
}

impl Symbol {
    /// A declaration with nothing but what every one has: no owner, role or
    /// type; set those with struct update.
    pub fn new(
        id: SymbolId,
        kind: SymbolKind,
        visibility: Visibility,
        file: PathBuf,
        name: impl Into<String>,
    ) -> Self {
        Self {
            id,
            kind,
            visibility,
            owner: None,
            file,
            name: name.into(),
            optional: false,
            type_ref: None,
            embedded: false,
            implementation: false,
            implements: Vec::new(),
        }
    }
}

/// Who may use a symbol, as the language defines it; `Internal` is
/// visible within a bounded unit such as a crate, but not outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Visibility {
    Public,
    Private,
    Internal,
}

/// What a symbol declares; the lowercase name is the `#kind` suffix of its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SymbolKind {
    Function,
    Method,
    Type,
    Field,
    /// A variant of an enum or a union.
    Variant,
    Const,
    Var,
    Interface,
    Test,
}

/// Project-stable identity: `module::owner::name#kind`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SymbolId(pub(crate) String);

impl SymbolId {
    /// Builds `module::owner::...::name#kind`; the result always satisfies [`SymbolId::parse`].
    pub fn new(module: &str, owners: &[&str], name: &str, kind: SymbolKind) -> Self {
        let mut id = module.to_owned();
        for part in owners.iter().chain([&name]) {
            id.push_str("::");
            id.push_str(part);
        }
        id.push('#');
        id.push_str(kind.as_str());
        Self(id)
    }

    /// The id text, `module::owner::name#kind`.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Accepts an id built elsewhere, such as by a plugin: `module::name`
    /// parts ending in `#kind` with a known kind.
    pub fn parse(id: &str) -> Option<Self> {
        let (head, kind) = id.rsplit_once('#')?;
        let kind = SymbolKind::ALL.iter().any(|k| k.as_str() == kind);
        (kind && head.contains("::")).then(|| Self(id.to_owned()))
    }

    /// The id without its kind, `module::owner::name`: what code writes to
    /// name the declaration.
    pub fn qualified(&self) -> &str {
        self.0.rsplit_once('#').map_or(&self.0, |(head, _)| head)
    }

    /// Path of the module that declares the symbol.
    pub fn module(&self) -> &str {
        self.0
            .split_once("::")
            .map_or(&self.0, |(module, _)| module)
    }
}

impl std::borrow::Borrow<str> for SymbolId {
    fn borrow(&self) -> &str {
        &self.0
    }
}

/// One place where code names a declaration; unresolved targets stay
/// [`Target::Path`] after [`Project::merge`] when they are unknown or ambiguous.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Reference {
    pub kind: ReferenceKind,
    /// The declaration that holds the place: a symbol, or the module of the
    /// file when the place is at the top level.
    pub from: Node,
    pub to: Target,
    pub resolution: Resolution,
    /// The identifier that names the target.
    pub span: Span,
    /// When the use is evaluated, see [`When`].
    #[serde(default)]
    pub when: When,
    /// The target is declared outside the project; it is never looked up in it.
    #[serde(default)]
    pub external: bool,
    /// The arguments of a call, in order; none for any other kind.
    #[serde(default)]
    pub arguments: Vec<Argument>,
}

/// One argument of a call reference.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Argument {
    /// The value is a compile-time constant or a literal.
    pub constant: bool,
    /// The span of the argument when it is a function literal.
    pub function: Option<Span>,
    /// The name of the callee's parameter the argument is bound to, where the
    /// provider resolves it.
    pub parameter: Option<String>,
}

/// What a [`Reference`] does with its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ReferenceKind {
    /// The name is called, constructed or used as a decorator.
    Call,
    /// Everything else that uses the value of the name.
    Read,
    /// The name is assigned, incremented or deleted.
    Write,
    /// The name is in a type position, a conversion, a composite literal or a
    /// base.
    Type,
    /// An import as written; its target is a module.
    Import,
}

impl ReferenceKind {
    /// Whether the kind counts for `references` of its target: a use of the
    /// value or the type, not a call and not an import.
    pub fn is_use(self) -> bool {
        matches!(self, Self::Read | Self::Write | Self::Type)
    }
}

/// When the use a [`Reference`] states is evaluated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum When {
    /// When the code that holds the use runs: the body of a function.
    #[default]
    Call,
    /// As the module loads, in the order the file is written: an initializer,
    /// a decorator, a class base or the top-level code of a file.
    Load,
}

impl When {
    /// Whether this is the default.
    pub fn is_call(&self) -> bool {
        matches!(self, Self::Call)
    }
}

/// How reliable a [`Reference`]'s target is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Resolution {
    /// The target comes from type information.
    Semantic,
    /// The target comes from names alone.
    Syntactic,
    /// A guess: the source may use the target. Callers, callees and other
    /// counting analyses ignore such references; [`Project::references`] keeps them
    /// so a rule asking "might this be used" fails safe.
    Heuristic,
    /// The name as written, which nothing denotes: never looked up among the
    /// symbols of the project.
    Unresolved,
}

/// A vertex of the dependency graph: a whole module or one symbol.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Node {
    Module(String),
    Symbol(SymbolId),
}

/// Reference target. `Path` is resolved by [`Project::merge`]: a module path, a full
/// symbol id (`module::owner::name#kind`), or a kind-less id
/// (`module::owner::name`) that names exactly one symbol.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Target {
    Resolved(Node),
    Path(String),
}

/// A comment of a file. Comments are facts about a file's text, so the
/// locator is the `span` and nothing here is specific to code: any provider
/// of a text artifact can state them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Comment {
    pub file: PathBuf,
    pub span: Span,
    /// Source text with the comment markers; adjacent line comments form one
    /// comment, their lines joined by `\n`.
    pub text: String,
    /// The symbol this comment is the documentation of, as the host settles it.
    #[serde(default)]
    pub attached_to: Option<SymbolId>,
}

impl Comment {
    /// Whether a comment of this text speaks of what holds it (`//!`, `/*!`),
    /// not of what follows.
    pub fn is_inner(text: &str) -> bool {
        text.starts_with("//!") || text.starts_with("/*!")
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Index {
    symbols: BTreeMap<SymbolId, usize>,
    in_file: BTreeMap<PathBuf, Vec<usize>>,
    functions: BTreeMap<SymbolId, usize>,
    places: BTreeMap<SymbolId, usize>,
    /// What the references say, by the symbol at the end that is asked.
    reverse: Arc<Reverse>,
    /// Where the references refer to a symbol from.
    sites: Arc<Sites>,
    /// The position in `references` where the references of each file start,
    /// in order: a reference stands in the file whose run it is in.
    runs: Vec<Run>,
    /// Positions in `references` of the references that start at a symbol.
    references_from: BTreeMap<SymbolId, Vec<usize>>,
    /// Positions in `references` of the references evaluated as a file loads,
    /// by file.
    loads: BTreeMap<PathBuf, Vec<usize>>,
}

/// A reference with the file it stands in: what `sites` lists per target.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Located {
    pub file: PathBuf,
    pub reference: Reference,
}

/// Where in the references the run of one file starts, and the file.
pub(crate) type Run = (usize, PathBuf);

impl Deref for Project {
    type Target = Fragment;

    fn deref(&self) -> &Fragment {
        &self.inner.all
    }
}

impl Project {
    /// Sorts and indexes `parts`, then resolves reference targets; never
    /// fails: what it drops or leaves ambiguous is reported by [`Project::notices`].
    pub fn merge(parts: impl IntoIterator<Item = Fragment>) -> Self {
        let (mut all, mut notices, runs) = sorted_union(parts);
        let ambiguous = resolve_all(&mut all);
        if ambiguous > 0 {
            notices.push(ambiguity(ambiguous));
        }
        let table = Table::of(&all);
        let sites = sites_of(&all, &table, &runs);
        let implemented: Vec<(SymbolId, SymbolId)> = all
            .symbols
            .iter()
            .flat_map(|symbol| {
                symbol.implements.iter().filter_map(|to| match to {
                    Target::Resolved(Node::Symbol(to)) => Some((symbol.id.clone(), to.clone())),
                    _ => None,
                })
            })
            .collect();
        let reverse = Reverse::link(&table, all.references.iter(), &implemented);
        Self::indexed(
            all,
            (Arc::new(reverse), Arc::new(Sites(sites))),
            runs,
            notices,
        )
    }

    /// The project of slices resolved against one table, in the order of
    /// their paths, with the references of all of them: what `merge` makes of
    /// the fragments, without resolving or linking anything again.
    pub fn assemble<'a>(
        resolved: impl IntoIterator<Item = &'a Resolved>,
        (relations, sites): (&Relations, &Arc<Sites>),
    ) -> Self {
        let mut all = Fragment::default();
        let mut ambiguous = 0;
        let mut runs = Vec::new();
        for resolved in resolved {
            ambiguous += resolved.ambiguous;
            let slice = &resolved.slice;
            let part = &slice.fragment;
            all.files.extend(part.files.iter().cloned());
            all.modules.extend(part.modules.iter().cloned());
            all.symbols.extend(part.symbols.iter().cloned());
            all.places.extend(part.places.iter().cloned());
            all.functions.extend(part.functions.iter().cloned());
            all.comments.extend(part.comments.iter().cloned());
            if !part.references.is_empty() {
                runs.push((all.references.len(), slice.path.clone()));
            }
            all.references.extend(part.references.iter().cloned());
        }
        let mut notices: Vec<String> = settle(&mut all).into_iter().collect();
        if ambiguous > 0 {
            notices.push(ambiguity(ambiguous));
        }
        Self::indexed(
            all,
            (relations.reverse.clone(), sites.clone()),
            runs,
            notices,
        )
    }

    fn indexed(
        all: Fragment,
        (reverse, sites): (Arc<Reverse>, Arc<Sites>),
        runs: Vec<Run>,
        notices: Vec<String>,
    ) -> Self {
        let mut index = Index::new(&all);
        index.reverse = reverse;
        index.sites = sites;
        index.runs = runs;
        index.loads = load_order::index(&all, &index);
        Self {
            inner: Arc::new(Merged {
                all,
                index,
                notices,
            }),
            documents: Vec::new(),
        }
    }

    /// The same project with these documents, sorted by file and line.
    pub fn with_documents(mut self, mut documents: Vec<Document>) -> Self {
        documents.sort_by(|a, b| (&a.file, a.at, &a.name).cmp(&(&b.file, b.at, &b.name)));
        self.documents = documents;
        self
    }

    /// The documents of the project that are not code, in file order.
    pub fn documents(&self) -> &[Document] {
        &self.documents
    }

    /// Things merging dropped or could not decide, for the user to see.
    pub fn notices(&self) -> &[String] {
        &self.inner.notices
    }

    /// The references that stand in `file`, in source order.
    fn references_in<'a>(&'a self, file: &Path) -> impl Iterator<Item = &'a Reference> + use<'a> {
        in_file(&self.inner.all.references, &self.inner.index.runs, file)
    }
}

impl Index {
    /// The positions of the symbols, functions and references of `all`.
    fn new(all: &Fragment) -> Self {
        let mut index = Self::default();
        for (at, symbol) in all.symbols.iter().enumerate() {
            index.symbols.insert(symbol.id.clone(), at);
            index
                .in_file
                .entry(symbol.file.clone())
                .or_default()
                .push(at);
        }
        for (at, place) in all.places.iter().enumerate() {
            index.places.insert(place.symbol.clone(), at);
        }
        for (at, function) in all.functions.iter().enumerate() {
            index.functions.insert(function.symbol.clone(), at);
        }
        for (at, reference) in all.references.iter().enumerate() {
            if let Node::Symbol(from) = &reference.from {
                index
                    .references_from
                    .entry(from.clone())
                    .or_default()
                    .push(at);
            }
        }
        index
    }
}

pub(super) fn ambiguity(count: usize) -> String {
    format!("{count} reference target(s) matched several symbols and stayed unresolved")
}

/// A value as the text of a command line: a string as it is, any other value
/// as JSON.
pub fn text_of(value: &serde_json::Value) -> String {
    value
        .as_str()
        .map_or_else(|| value.to_string(), str::to_owned)
}

/// The items of `items` that the runs of `file` span: each run lasts until
/// the next one starts.
fn in_file<'a, T>(
    items: &'a [T],
    runs: &[Run],
    file: &Path,
) -> impl Iterator<Item = &'a T> + use<'a, T> {
    let spans: Vec<Range<usize>> = runs
        .iter()
        .enumerate()
        .filter(|(_, run)| run.1 == file)
        .map(|(at, run)| run.0..runs.get(at + 1).map_or(items.len(), |next| next.0))
        .collect();
    spans.into_iter().flat_map(move |span| items[span].iter())
}
