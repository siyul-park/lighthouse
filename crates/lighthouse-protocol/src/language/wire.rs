use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use url::Url;

pub use super::source::{
    Mapping, Source, TextMapSegment, pointer_child, pointer_tokens, pointer_value,
};
use super::{
    frame::ErrorObject,
    source::{validate_source_range, validate_text_map},
};

/// Every method with its params and result. Exists to anchor the schema.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Methods {
    pub initialize: Call<InitializeParams, InitializeResult>,
    #[serde(rename = "lighthouse/index")]
    pub index: Call<IndexParams, IndexResult>,
}

/// Params and result types of one method.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
pub struct Call<P, R> {
    pub params: P,
    pub result: R,
}

/// First request, sent by the host. Fields of protocol messages are camelCase;
/// fields of the code model are snake_case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InitializeParams {
    pub protocol_version: String,
    pub client_info: Implementation,
    /// The project root; exactly one folder for now.
    pub workspace_folders: Vec<WorkspaceFolder>,
}

impl InitializeParams {
    /// The project root: the path of the one workspace folder.
    pub fn root(&self) -> Result<PathBuf, ErrorObject> {
        let [folder] = self.workspace_folders.as_slice() else {
            return Err(ErrorObject::invalid_params(format!(
                "expected one workspace folder, got {}",
                self.workspace_folders.len()
            )));
        };
        folder.path().map_err(ErrorObject::invalid_params)
    }
}

/// A root of the workspace, as in LSP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WorkspaceFolder {
    /// `file://` URI of the directory, percent-encoded as RFC 8089 says.
    pub uri: String,
    /// The directory's name.
    pub name: String,
}

impl WorkspaceFolder {
    /// The folder at the absolute directory `path`.
    pub fn at(path: &Path) -> Result<Self, String> {
        let uri = Url::from_directory_path(path)
            .map_err(|()| format!("`{}` is not an absolute path", path.display()))?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        Ok(Self {
            uri: uri.into(),
            name: name.into_owned(),
        })
    }

    /// The directory the folder names; fails for a URI that is not a `file://`
    /// path of this machine.
    pub fn path(&self) -> Result<PathBuf, String> {
        Url::parse(&self.uri)
            .ok()
            .and_then(|uri| uri.to_file_path().ok())
            .ok_or_else(|| format!("`{}` is not a file URI", self.uri))
    }
}

/// Name and version of a peer: `clientInfo` of the host, `serverInfo` of the
/// plugin. For diagnostics, except that the plugin's name is its id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Implementation {
    pub name: String,
    pub version: String,
}

/// A plugin's answer to `initialize`: who it is, which protocol it speaks, and
/// what it offers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InitializeResult {
    /// Must equal the host's protocol version.
    pub protocol_version: String,
    /// `name` is the plugin id; it must equal the `id` of its
    /// `lighthouse-plugin.toml`.
    pub server_info: Implementation,
    pub capabilities: ServerCapabilities,
}

/// What a plugin offers: the languages it indexes and the models it serves.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ServerCapabilities {
    pub languages: Vec<LanguageManifest>,
    /// The models the plugin offers, as OpenAI's list object; empty for a
    /// language plugin.
    #[serde(default, skip_serializing_if = "crate::ListModelResponse::is_empty")]
    pub models: crate::ListModelResponse,
}

impl InitializeResult {
    /// The answer of plugin `id` at `version`, speaking this crate's protocol.
    pub fn new(
        id: impl Into<String>,
        version: impl Into<String>,
        languages: Vec<LanguageManifest>,
        models: Vec<crate::Model>,
    ) -> Self {
        Self {
            protocol_version: crate::VERSION.to_owned(),
            server_info: Implementation {
                name: id.into(),
                version: version.into(),
            },
            capabilities: ServerCapabilities {
                languages,
                models: crate::ListModelResponse::new(models),
            },
        }
    }
}

/// What a language provider declares: the language it indexes, how the host
/// routes files to it and what it guarantees. A plugin's `initialize` result
/// lists one per language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct LanguageManifest {
    pub id: String,
    /// The names the language goes by in a document, as GitHub Linguist's
    /// `aliases` are: what a fenced code block may call it (`golang`, `rs`).
    /// Matched without regard to case; no two languages of a project have one
    /// alike.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// Project-relative path globs; `*` and `?` never cross `/`, a `**`
    /// component matches any number of directories.
    pub globs: Vec<String>,
    /// Files this language does not claim although `globs` match them: the
    /// same key, syntax and meaning as a plugin's `ignores` (gitignore
    /// patterns, rooted at the project), scoped to this language as ESLint's
    /// `ignores` is to the `files` beside it. Other languages still see them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ignores: Vec<String>,
    /// Among providers matching a file, the higher priority wins.
    #[serde(default)]
    pub priority: i32,
    /// A fallback language claims a file only when no other language does.
    #[serde(default, skip_serializing_if = "is_false")]
    pub fallback: bool,
    #[serde(default)]
    pub conventions: Conventions,
    /// The comment syntax of the language, as an editor's language
    /// configuration declares it. The host reads suppression directives from
    /// the comments of a language that declares one and writes them in it.
    #[serde(default, skip_serializing_if = "Comments::is_empty")]
    pub comments: Comments,
    /// Known values: `semantic-references`, `calls`, `extent`,
    /// `complete-references`, `overlays` and `source-ast`.
    /// Hosts ignore unknown values. `comments` is not one: it is derived from
    /// `comments` above, and a manifest that lists it is refused.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// The language evaluates a file's declarations in the order they are
    /// written (Python, JavaScript, TypeScript): a name must be bound above
    /// the code that uses it as the module loads. The host then keeps the
    /// references whose `when` is `load` in order when it moves declarations;
    /// languages with order-free package scope (Go, Rust) leave it unset.
    #[serde(default, skip_serializing_if = "is_false")]
    pub ordered_declarations: bool,
    /// How the host groups the language's files into the units it indexes and
    /// caches: a provider is asked only for the units whose content, or whose
    /// imports' `api`, changed.
    #[serde(default)]
    pub units: Units,
}

/// The comment tokens of a language, in the shape of VS Code's language
/// configuration (`comments.lineComment`, `comments.blockComment`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Comments {
    /// What starts a comment that runs to the end of the line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line_comment: Option<String>,
    /// What opens and what closes a comment that may span lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block_comment: Option<[String; 2]>,
    /// The exact text the host writes before `lighthouse:` when it adds a
    /// directive; by default the line token and a space, else the block open
    /// and a space (the block close follows the directive, after a space). Go
    /// declares `//`, because godoc leaves out only `//lighthouse:`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directive: Option<String>,
}

impl Comments {
    /// A language whose comments run from `token` to the end of the line.
    pub fn line(token: &str) -> Self {
        Self {
            line_comment: Some(token.to_owned()),
            ..Self::default()
        }
    }

    /// The same syntax, with comments that open with `open` and close with
    /// `close`.
    #[must_use]
    pub fn with_block(self, open: &str, close: &str) -> Self {
        Self {
            block_comment: Some([open.to_owned(), close.to_owned()]),
            ..self
        }
    }

    /// The same syntax, with the text that is written before a directive.
    #[must_use]
    pub fn with_directive(self, directive: &str) -> Self {
        Self {
            directive: Some(directive.to_owned()),
            ..self
        }
    }

    /// The comment that holds `directive` (text that starts with
    /// `lighthouse:`) as the host writes it: the declared prefix, or the line
    /// token and a space, or else a block comment around it. `None` when the
    /// language declares no comment token.
    pub fn comment_of(&self, directive: &str) -> Option<String> {
        if let Some(token) = &self.line_comment {
            let prefix = self
                .directive
                .clone()
                .unwrap_or_else(|| format!("{token} "));
            return Some(format!("{prefix}{directive}"));
        }
        let [open, close] = self.block_comment.as_ref()?;
        let prefix = self.directive.clone().unwrap_or_else(|| format!("{open} "));
        Some(format!("{prefix}{directive} {close}"))
    }

    /// Whether the language declares no comment token.
    pub fn is_empty(&self) -> bool {
        self.line_comment.is_none() && self.block_comment.is_none()
    }

    /// What is wrong with the declaration: an empty token.
    pub fn problem(&self) -> Option<&'static str> {
        let empty = |token: &String| token.trim().is_empty();
        if self.line_comment.as_ref().is_some_and(empty) {
            return Some("`line_comment` is empty");
        }
        if let Some([open, close]) = &self.block_comment
            && (empty(open) || empty(close))
        {
            return Some("`block_comment` has an empty token");
        }
        if self.directive.as_ref().is_some_and(empty) {
            return Some("`directive` is empty");
        }
        if self.is_empty() && self.directive.is_some() {
            return Some("`directive` needs a comment token");
        }
        None
    }
}

/// The mapping from files to units, declared by the language as Bazel and
/// Pants declare their package boundaries. The host applies it to the paths of
/// the files; a provider is not asked.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Units {
    pub by: UnitsBy,
    /// With `by: manifest`, the file name that marks a unit's root, such as
    /// `Cargo.toml`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub manifest: Option<String>,
    /// Names of the files that decide how every file of the language is read
    /// (`go.mod`, `tsconfig.json`): the content of each file of such a name is
    /// part of the key of every unit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings: Vec<String>,
    /// Names of the environment variables that decide it too (`GOOS`): their
    /// values are part of the key of every unit.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
}

/// What a unit is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum UnitsBy {
    /// The files of one directory (a Go package).
    Directory,
    /// One file (a TypeScript or Python module).
    #[default]
    File,
    /// The files below a manifest, down to the next manifest (a Rust crate).
    Manifest,
}

/// Layout conventions of a language that the host cannot infer from its files.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Conventions {
    /// Globs of test files.
    #[serde(default)]
    pub test_globs: Vec<String>,
    /// How tests are named after the symbols they own. The project may
    /// replace each part in `[languages.<id>] testNaming`.
    #[serde(default)]
    pub test_naming: TestNaming,
}

/// The convention that ties a top-level test function to the public symbol it
/// owns: Go writes `TestGet` and `TestGet_Missing`, Rust writes `get` in
/// snake case and tests a whole crate from `tests/`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TestNaming {
    /// Prefix of an owner test's name (`Test` in Go); a test without it is
    /// not an owner test.
    pub prefix: String,
    /// Names are compared in snake case (Rust tests are `snake_case`).
    pub snake_case: bool,
    /// `TestGet_Missing` is a second owner of `Get`, not a case of it.
    pub variants: bool,
    /// The tests of a module that tests an ancestor module also name the
    /// symbols of the nested module: the integration tests of a crate test
    /// all of it.
    pub ancestors: bool,
}

impl Default for TestNaming {
    fn default() -> Self {
        Self {
            prefix: "Test".to_owned(),
            snake_case: false,
            variants: true,
            ancestors: false,
        }
    }
}

/// Index request: the units whose result the host does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IndexParams {
    pub project: ProjectRef,
    /// Registered provider key for this invocation.
    pub language: String,
    /// Sorted by id.
    pub units: Vec<UnitRef>,
    /// Every file of the language that the project holds, sorted: what the
    /// analysis of a unit may need to see of the others, as a crate sees the
    /// crates around it. Only the files of `units` are indexed.
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub context: Context,
}

/// A unit to index: its files, or the regions selected in the host files.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnitRef {
    /// The unit's identity in the language: its directory, file or manifest
    /// directory, project-relative and `/`-separated (`.` for the root);
    /// `#regions` for the regions selected in the project's files.
    pub id: String,
    /// The files of the unit, sorted by path; empty for the unit of regions.
    #[serde(default)]
    pub files: Vec<FileRef>,
    /// Regions already selected by the common source engine, by host file,
    /// sorted by path: all the regions of the language make one unit, as the
    /// analysis of one may read the others.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regions: Vec<EmbeddedFile>,
    /// The host's key of the unit: BLAKE3 of what its result depends on at
    /// the host's end. A provider may use it as a name and need not read it.
    pub key: String,
    /// The `api` of each unit the last result of this one imported, as the
    /// host holds it now: what the provider may compute this unit's `api`
    /// from instead of reading the imports again.
    #[serde(default)]
    pub imports: BTreeMap<String, String>,
}

/// A file to index; the plugin reads its content from disk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileRef {
    /// Project-relative, `/`-separated.
    pub path: String,
    /// SHA-256 of the file content, lowercase hex.
    pub hash: String,
    /// Return the parsed tree of this file to the common source selector.
    #[serde(default, skip_serializing_if = "is_false")]
    pub source_ast: bool,
}

/// Host-side settings that accompany an index request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Context {
    /// Per-language options from `[languages.<id>]`, keyed by language id.
    #[serde(default)]
    pub options: BTreeMap<String, Value>,
    /// Texts that replace requested files, see [`Overlay`]; absent when there
    /// are none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlays: Option<Vec<Overlay>>,
}

/// The text that stands in for a file: a provider reads it instead of the
/// file on disk, and must not read the disk for that path. Hosts send every
/// overlay of the run, as a fix run verifies edits before writing them and a
/// unit may read a file of another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Overlay {
    pub path: String,
    pub text: String,
}

/// The project an index request belongs to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct ProjectRef {
    /// Absolute path of the project root.
    pub root: String,
}

/// A plugin's answer to `index`: the result of each requested unit plus what
/// concerns the whole request. There is no answer of "unchanged": every requested
/// unit comes back whole, and the host's equality of what it stored does the
/// cutoff.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct IndexResult {
    /// One per requested unit, ordered by id.
    pub units: Vec<UnitResult>,
    /// Messages that leave the analysis complete.
    #[serde(default)]
    pub notices: Vec<String>,
    /// Files or scopes that could not be analyzed. A file listed here may
    /// still have a fragment with whatever could be recovered.
    #[serde(default)]
    pub incomplete: Vec<Incomplete>,
    /// Where the provider's time went, phase by phase, for the host's
    /// `--timings`; it changes nothing in the analysis.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timings: Vec<PhaseTime>,
}

/// The result of one unit.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct UnitResult {
    pub id: String,
    /// One fragment per analyzed file, ordered by path.
    pub fragments: Vec<Fragment>,
    /// Serialized ASTs and independent source-map sidecars requested for selection.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
    /// A hash of everything the unit's files hold, bodies included: the
    /// provider's own, opaque to the host.
    pub body: String,
    /// A hash of what an importer can see of the unit: its exported
    /// declarations and their types, and the `api` of what it imports, so
    /// that it composes. A change of `body` that leaves it equal is cut off at
    /// the host: the importers keep their results.
    pub api: String,
    /// The ids of the units of the project this one imports, sorted; `*`
    /// stands for every unit, when the analysis of this one reads what any
    /// other declares.
    #[serde(default)]
    pub imports: Vec<String>,
    /// Absolute paths of files outside the project whose content the answer
    /// depended on (a `replace` target, a workspace member). The host records
    /// them with the answer, as a depfile does, and asks again when one
    /// changed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reads: Vec<String>,
    /// Messages about this unit that leave its analysis complete. The host
    /// keeps them with the unit and shows them again when it takes the unit
    /// as it is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notices: Vec<String>,
    /// Files of this unit that could not be analyzed, kept as `notices` are.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub incomplete: Vec<Incomplete>,
}

/// How long one phase of an index request took in the provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PhaseTime {
    /// What the provider calls the phase, such as `load` or `analyse`.
    pub phase: String,
    /// Microseconds the phase took, summed over its runs.
    pub micros: u64,
}

/// One physical host document and regions selected for destination-provider analysis.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EmbeddedFile {
    pub path: String,
    pub hash: String,
    pub text: String,
    #[serde(default)]
    pub test: bool,
    /// The language of the file's code when it is no code of the language of
    /// the file itself; the language of the file otherwise.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub analysis_language: Option<String>,
    /// The language of the file evaluates its declarations in the order they
    /// are written.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ordered: bool,
    /// What the provider of the file says of it besides that, by name, as the
    /// natives its manifest declares (`[[spec.attributes]]`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, serde_json::Value>,
    pub regions: Vec<EmbeddedRegion>,
}

/// A region an injection selected, routed to the provider of its language.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct EmbeddedRegion {
    pub id: String,
    /// The injection that selected the region.
    pub injection_id: String,
    /// JSON Pointer of the selected candidate in the host AST.
    pub node_pointer: String,
    /// JSON Pointer of the exact scalar whose text is analyzed.
    pub source_pointer: String,
    /// The exact registered destination provider key.
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub syntax: Option<String>,
    #[serde(default)]
    pub context: Value,
    pub text: String,
    /// Whole source-scalar range, used when text_map is absent.
    pub source_range: [u32; 2],
    /// Fine-grained mapping from text bytes to the physical host file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_map: Option<Vec<TextMapSegment>>,
}

impl EmbeddedRegion {
    /// Whether the original scalar range and the decoded-text map are valid
    /// against the host text.
    pub fn validate(&self, host: &str) -> Result<(), String> {
        let pointer = self.source_pointer.as_str();
        let range = validate_source_range(self.source_range, host, pointer)?;
        match &self.text_map {
            Some(segments) => validate_text_map(segments, &self.text, host, Some(range), pointer),
            None => Ok(()),
        }
    }
}

/// Part of the request that was not analyzed; "not checked" is not "passed".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Incomplete {
    /// Project-relative path; absent when the gap is not tied to one file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub reason: String,
}

/// Code-model contribution of one file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Fragment {
    pub file: FileInfo,
    #[serde(default)]
    pub modules: Vec<Module>,
    #[serde(default)]
    pub symbols: Vec<Symbol>,
    /// The references of the file, grouped by the declaration that holds them.
    #[serde(default)]
    pub references: Vec<Holder>,
    #[serde(default)]
    pub functions: Vec<FunctionSummary>,
    /// Comments of the file in source order. Added in 0.1 before 1.0; a
    /// plugin that does not know comments omits the field.
    #[serde(default)]
    pub comments: Vec<Comment>,
}

/// Identity and classification of an indexed file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FileInfo {
    pub path: String,
    /// The stem of the file: its name without the extension and what its
    /// language reads as no part of the name (Go's build constraint
    /// suffixes). Absent when it is the file's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stem: Option<String>,
    /// The provider read the file from its source alone, as it does a test
    /// file the build context excludes: its tests count for what their names
    /// say, and no rule judges it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub syntactic: bool,
    /// What the provider says of the file besides that, by name, as the
    /// natives its manifest declares (`[[spec.attributes]]`): the `edition`
    /// of a Rust file's crate, the `blocks` of a Go file. A program names one
    /// as `{{ request.file.<name> }}`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, serde_json::Value>,
}

/// Package, directory or namespace; `path` identifies it project-wide.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Module {
    pub path: String,
    /// Name the language gives the module, such as a Go package name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Path of the module whose public surface this one tests from outside.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test_of: Option<String>,
}

/// A named declaration; `id` is unique across the project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Symbol {
    /// `module::owner::name#kind`, see docs/plugin-protocol.md.
    pub id: String,
    pub kind: SymbolKind,
    pub visibility: Visibility,
    /// Id of the enclosing type or interface.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Project-relative path of the declaring file.
    pub file: String,
    pub span: Span,
    /// The whole declaration, from its first leading doc comment, attribute
    /// or annotation to its last token (capability `extent`). A spec of a
    /// grouped declaration, such as one constant of a Go `const (...)` block,
    /// has the spec's own lines. Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extent: Option<Span>,
    /// Where the body of a function, method or test starts, delimiters
    /// included, as the parser states it: the `{` of a block, else the first
    /// statement or the expression. Absent without a body. Added in 0.17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Position>,
    /// Where the body ends, exclusive: only for a body that does not end where
    /// `span` does. Added in 0.17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_end: Option<Position>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub name: String,
    /// A field a caller may leave out: a pointer, slice, map, function,
    /// channel or interface in Go; an `Option`, a collection or a
    /// `#[serde(default)]` field in Rust. Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    /// The type of a field, and since 0.17 the type a type declaration is
    /// written with when it is no struct, class, interface or enum body (a
    /// defined type or an alias).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_ref: Option<TypeRef>,
    /// A field that embeds its type (a Go field written without a name), whose
    /// methods the struct gets as its own. Added in 0.9.
    #[serde(default, skip_serializing_if = "is_false")]
    pub embedded: bool,
    /// A type of a language that satisfies interfaces by structure: the
    /// sorted, unique keys of the methods a value of it can be called with,
    /// those it gets from embedded fields included. A key is opaque to the
    /// host: two keys are equal exactly when the methods are interchangeable
    /// to an interface.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub provides: Vec<String>,
    /// An interface of such a language that a type can satisfy: the sorted,
    /// unique keys of its methods, which a type satisfies when it provides all
    /// of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// The host states `implements` on every type that provides what the
    /// interface requires.
    #[serde(default, skip_serializing_if = "is_false")]
    pub implementable: bool,
    /// The declarations this one implements, as symbol ids or kind-less symbol
    /// ids (`module::owner::name`): the interfaces a type declares it
    /// implements (a Rust `impl Trait for T`, a TypeScript `implements`
    /// clause, a Python base class that is a contract), and for a method the
    /// method of a project trait it implements. A language that satisfies
    /// interfaces by structure states none: the host settles them from
    /// `provides` and `requires`. Added in 0.13.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub implements: Vec<String>,
}

/// `end` is exclusive.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

impl Span {
    /// The empty span at `line` and `col`.
    pub fn at(line: u32, col: u32) -> Self {
        let position = Position { line, col };
        Self {
            start: position,
            end: position,
        }
    }
}

/// 1-based line and column; the column counts bytes.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, JsonSchema,
)]
pub struct Position {
    pub line: u32,
    pub col: u32,
}

/// Who may use a symbol, as its language defines it; `internal` means visible
/// within a bounded unit such as a crate, not outside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Visibility {
    Public,
    Private,
    Internal,
}

/// What a symbol declares; the kebab-case name is the `#kind` suffix of its id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SymbolKind {
    Function,
    Method,
    Type,
    Field,
    Variant,
    Const,
    Var,
    Interface,
    Test,
}

/// The references one declaration holds, in source order: a symbol, or the
/// module of the file for the places at the top level. A declaration may head
/// several groups; the host reads them in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Holder {
    pub from: Node,
    pub references: Vec<Reference>,
}

impl Fragment {
    /// Adds a reference held by `from`, to the last group when that is the
    /// holder's and to a new group otherwise.
    pub fn hold(&mut self, from: Node, reference: Reference) {
        match self.references.last_mut() {
            Some(last) if last.from == from => last.references.push(reference),
            _ => self.references.push(Holder {
                from,
                references: vec![reference],
            }),
        }
    }
}

/// One place where code names a declaration: a call, a read, a write, a type
/// use or an import. A name used at several places is one reference per place.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Reference {
    pub kind: ReferenceKind,
    /// A module path, a symbol id, or a kind-less symbol id
    /// (`module::owner::name`) that names exactly one symbol.
    pub to: String,
    pub resolution: Resolution,
    /// The span of the identifier that names the target.
    pub span: Span,
    /// When the use is evaluated: `call` (the default) when the code that
    /// holds it runs, `load` when it runs as the module executes, as the
    /// initializer of a variable or a class field, a decorator, a class base
    /// or a default argument (Python), or the top-level code of the file. A
    /// `load` use of a name needs the name bound above it (languages that
    /// declare `ordered_declarations`).
    #[serde(default, skip_serializing_if = "When::is_call")]
    pub when: When,
    /// The target is declared outside the project, and is not looked up in it.
    /// The provider says so; the host does not infer it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub external: bool,
    /// The arguments of a call, in order; none for any other kind and for a
    /// call written without arguments. The capability `calls` states them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<Argument>,
}

/// One argument of a call.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Argument {
    /// The value is a compile-time constant or a literal. Go states named
    /// constants too (`go/types`); the other languages state literals only.
    #[serde(default, skip_serializing_if = "is_false")]
    pub constant: bool,
    /// The span of the argument when it is a function literal (a closure, an
    /// arrow function, a lambda): the host derives which calls enclose a place
    /// from these spans.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub function: Option<Span>,
    /// The name of the callee's parameter the argument is bound to, as its
    /// declaration spells it (the relation of Roslyn
    /// `IArgumentOperation.Parameter`). A variadic parameter's name repeats
    /// for each argument it takes. Absent where the provider does not resolve
    /// the declaration of the callee, the parameter has no name, or the
    /// argument binds several parameters or none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameter: Option<String>,
}

/// When the use a reference states is evaluated.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum When {
    /// When the code that holds the use runs: the body of a function.
    #[default]
    Call,
    /// As the module loads, in the order the file is written.
    Load,
}

impl When {
    /// Whether this is the default, which the wire leaves out.
    pub fn is_call(&self) -> bool {
        matches!(self, Self::Call)
    }
}

/// How reliable a reference's target is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Resolution {
    /// The target comes from type information.
    Semantic,
    /// The target comes from names alone.
    Syntactic,
    /// A guess: the reference says the source may use the target, never that it
    /// does. Analyzers that count calls or dependencies ignore such references; a
    /// rule asking whether something might be used may honor them.
    Heuristic,
    /// The name is stated as written and nothing denotes it: the target of a
    /// method called on a value whose type is unknown, or of a macro. The host
    /// never looks it up among the symbols of the project.
    Unresolved,
}

/// What a reference does with its target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum ReferenceKind {
    /// The name is called, constructed or used as a decorator.
    Call,
    /// Everything else that uses the value of the name.
    Read,
    /// The name is assigned, incremented or deleted; a compound assignment is
    /// one write.
    Write,
    /// The name is in a type position, a conversion, a composite literal or a
    /// base.
    Type,
    /// An import as written; its target is a module.
    Import,
}

/// A reference endpoint: a whole module or one symbol.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Node {
    Module(String),
    Symbol(String),
}

/// Size and shape measures of one function or method, keyed by its symbol id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FunctionSummary {
    pub symbol: String,
    /// Deepest level of nested constructs; a flat body is 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub max_nesting: u32,
    pub statements: u32,
    /// Statements directly in the body, not in nested blocks.
    pub top_level: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub params: u32,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub returns: u32,
    /// Leaf tokens of the body.
    pub tokens: u32,
    /// Control-flow constructs in source order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub flow: Vec<Flow>,
    /// The types of the parameters and results, receiver excluded, one entry
    /// per occurrence in order. Added in 0.1 before 1.0; empty when the plugin
    /// does not report types.
    #[serde(default, skip_serializing_if = "no_types")]
    pub signature: Signature,
    /// What the body does that a rule may flag, in source order; only a
    /// function with a body has any. Added in 0.1 before 1.0; empty when the
    /// plugin reports none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub events: Vec<Event>,
    /// The function implements a method that a trait or interface declares
    /// elsewhere (a method of a trait impl in Rust). Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub implementation: bool,
    /// The function builds a value of its owner type without taking one: an
    /// associated function without a receiver that returns `Self` or the
    /// owner. Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub constructs: bool,
    /// Target of the call the body consists of when it passes the receiver and
    /// every parameter on, in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwards_to: Option<String>,
    /// A method whose provider could not tell whether it implements an
    /// interface, because the interface may be in a unit it did not read: the
    /// host settles it from the interfaces of the language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
}

/// A method that implements an interface when some interface of the project
/// requires its key and a type that has the method provides all that
/// interface requires.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Pending {
    /// The key of the method, as in [`Symbol::provides`].
    pub key: String,
    /// Ids of the types that have the method: the receiver's type and the
    /// types of its unit that embed it, sorted.
    pub carriers: Vec<String>,
}

/// A control-flow construct and the number of enclosing nesting constructs,
/// nested functions included, around it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Flow {
    pub kind: FlowKind,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub nesting: u32,
    /// `switch`: arms other than the default arm.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub arms: u32,
    /// `logic`: operators in the run.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub operators: u32,
    /// `switch`: every arm, default included, is a single return.
    #[serde(default, skip_serializing_if = "is_false")]
    pub returning: bool,
    /// `if`, `else-if`: without an `else` and with a body of one statement,
    /// what that statement is, when it is one of these. Added in 0.17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then: Option<Then>,
    /// With `then`: what a `call` calls, or what a `throw` throws or
    /// constructs, spelled as the `to` of a reference; absent when it is no
    /// name. Added in 0.17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// `if`, `else-if`: `value` when some operand of the condition's `and` and
    /// `or` is a value tested as it stands. Absent when every operand compares
    /// or negates, and for other constructs. Added in 0.17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<Condition>,
}

/// The one statement of a branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Then {
    Return,
    Break,
    Continue,
    Goto,
    /// What raises in the language: `throw`, `raise`, the `panic` of Go and
    /// Rust.
    Throw,
    Call,
}

/// How an `if` tests its condition when not every operand compares or negates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Condition {
    /// A value tested as it stands.
    Value,
}

/// Normalized control-flow construct, the same for every language; `assert` is
/// a statement and no branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

/// A type as a signature or a field writes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TypeRef {
    /// The type as written, normalized: Go prints it with the full package
    /// path as qualifier (`context.Context`, `*example.com/m/x.T`,
    /// `[]string`); Rust prints the path text without whitespace
    /// (`Option<Ctx>`, `&mut Builder`).
    pub text: String,
    /// The project type it names, as a kind-less symbol id (`module::name`),
    /// with pointers, references and aliases stripped; a slice or map names
    /// nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Whether that named type is visible outside its module, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exported: Option<bool>,
}

/// The parameter and result types of a function, receiver excluded. A Rust
/// tuple result is one `results` entry.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Signature {
    #[serde(default)]
    pub params: Vec<TypeRef>,
    #[serde(default)]
    pub results: Vec<TypeRef>,
}

/// One body event and where it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Event {
    pub kind: EventKind,
    pub span: Span,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `error-compare`: the qualified names of the operands in source order,
    /// for a switch its tag and then its cases other than `nil`; `''` for one
    /// that names no package-level variable. Left out when every one is `''`.
    /// Added in 0.17.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub operands: Vec<String>,
    /// `error-assert`: whether the one asserted type implements `error`;
    /// absent where no one type is asserted. Added in 0.17.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asserts_error: Option<bool>,
}

/// What a function body does that a rule may flag; the same kinds for every
/// language, each only where the language has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// Go: `==` or `!=` between an operand of type `error` and one that is not
    /// `nil`, or a `switch` on an error with such a case (the detail is the
    /// text of the compared or switched operand).
    ErrorCompare,
    /// Go: a type assertion or type switch on an `error` value (the detail is
    /// the text of the asserted type, or of the switched operand).
    ErrorAssert,
    /// Go: a call of `fmt.Errorf` with a constant format, without argument
    /// indexes, that formats at least one argument implementing `error` (the
    /// detail is the verbs of those arguments, in order, joined by a space).
    ErrorFormat,
}

/// A comment of the file. Adjacent line comments are one comment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Comment {
    pub span: Span,
    /// Source text including the comment markers (`//`, `/* */`, `#`); the
    /// lines of one comment are joined by `\n`.
    pub text: String,
    /// Id of the symbol the comment is the documentation of, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attached_to: Option<String>,
}

fn no_types(signature: &Signature) -> bool {
    signature.params.is_empty() && signature.results.is_empty()
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

fn is_false(b: &bool) -> bool {
    !*b
}
