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
    frame::{ErrorObject, INVALID_PARAMS},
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
            return Err(ErrorObject::new(
                INVALID_PARAMS,
                format!(
                    "expected one workspace folder, got {}",
                    self.workspace_folders.len()
                ),
            ));
        };
        folder
            .path()
            .map_err(|message| ErrorObject::new(INVALID_PARAMS, message))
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
    /// Known values: `semantic-edges`, `extent`, `reference-sites`,
    /// `complete-references`, `overlays`, `source-ast` and `steps`.
    /// Hosts ignore unknown values. `comments` is not one: it is derived from
    /// `comments` above, and a manifest that lists it is refused.
    #[serde(default)]
    pub capabilities: Vec<String>,
    /// The language evaluates a file's declarations in the order they are
    /// written (Python, JavaScript, TypeScript): a name must be bound above
    /// the code that uses it as the module loads. The host then keeps the
    /// edges whose `when` is `load` in order when it moves declarations;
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
    /// Name prefixes that make a function a constructor, such as `New` in Go
    /// or `new` in Rust; a name is a constructor when it is a prefix or a
    /// prefix followed by a new word. The project may replace them in
    /// `[languages.<id>] constructorPrefixes`.
    #[serde(default)]
    pub constructor_prefixes: Vec<String>,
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
    #[serde(default)]
    pub edges: Vec<Edge>,
    #[serde(default)]
    pub functions: Vec<FunctionSummary>,
    #[serde(default)]
    pub tests: Vec<TestCase>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub name: String,
    /// Set on the declarations of test files whose purpose the language can
    /// tell; test entry points are `test` symbols and carry none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<SymbolRole>,
    /// A field a caller may leave out: a pointer, slice, map, function,
    /// channel or interface in Go; an `Option`, a collection or a
    /// `#[serde(default)]` field in Rust. Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub optional: bool,
    /// The type of a field. Added in 0.1 before 1.0.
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
    /// The host adds an `implements` edge from every type that provides what
    /// the interface requires.
    #[serde(default, skip_serializing_if = "is_false")]
    pub edges: bool,
}

/// What a declaration of a test file is for. Added in 0.1 before 1.0; a
/// plugin that cannot tell omits it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum SymbolRole {
    /// Test code that checks on behalf of tests, such as a function that takes
    /// the test framework's handle.
    TestHelper,
    /// Test data and code that builds it: types, constants, variables and
    /// functions that need no handle.
    Fixture,
}

/// `end` is exclusive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Span {
    pub start: Position,
    pub end: Position,
}

/// 1-based line and column; the column counts bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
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

/// A directed relation between two code-model nodes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Edge {
    pub kind: EdgeKind,
    pub from: Node,
    /// A module path, a symbol id, or a kind-less symbol id
    /// (`module::owner::name`) that names exactly one symbol.
    pub to: String,
    pub resolution: Resolution,
    /// Where the reference occurs: the span of the identifier that names the
    /// target (capability `reference-sites`). The same relation used at
    /// several places is one edge per place. Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<Span>,
    /// When the use is evaluated: `call` (the default) when the code that
    /// holds it runs, `load` when it runs as the module executes, as the
    /// initializer of a variable or a class field, a decorator, a class base
    /// or a default argument (Python), or the top-level code of the file. A
    /// `load` use of a name needs the name bound above it (languages that
    /// declare `ordered_declarations`).
    #[serde(default, skip_serializing_if = "When::is_call")]
    pub when: When,
}

/// When an edge's use is evaluated.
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

/// How reliable an edge's target is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum Resolution {
    /// The target comes from type information.
    Semantic,
    /// The target comes from names alone.
    Syntactic,
    /// A guess: the edge says the source may use the target, never that it
    /// does. Analyzers that count calls or dependencies ignore such edges; a
    /// rule asking whether something might be used may honor them.
    Heuristic,
}

/// The relation an edge states between its endpoints.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EdgeKind {
    Calls,
    References,
    Imports,
    Contains,
    Implements,
    AccessesPrivate,
}

/// An edge endpoint: a whole module or one symbol.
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
    pub max_nesting: u32,
    pub statements: u32,
    /// Statements directly in the body, not in nested blocks.
    pub top_level: u32,
    pub params: u32,
    pub returns: u32,
    /// Leaf tokens of the body.
    pub tokens: u32,
    /// Control-flow constructs in source order.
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
    /// Checks of a test file's function written out by hand: an `if` that
    /// compares and whose only effect is to fail the test. Added in 0.1
    /// before 1.0; zero when the plugin does not count them.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub manual_assertions: u32,
    /// The function implements a method that a trait or interface declares
    /// elsewhere (a method of a trait impl in Rust). Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub implementation: bool,
    /// The method of a project trait that this function implements, as a
    /// symbol id (a method of `impl Trait for T` in Rust); it tells two traits
    /// that share a method name apart. Added in 0.9.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub implements: Option<String>,
    /// The function builds a value of its owner type without taking one: an
    /// associated function without a receiver that returns `Self` or the
    /// owner. Added in 0.1 before 1.0.
    #[serde(default, skip_serializing_if = "is_false")]
    pub constructs: bool,
    /// The type a functional-option builder configures, as a symbol id: a
    /// function without a receiver whose only result is a function that takes
    /// that type or a pointer to it as its only parameter, or a named type of
    /// the package whose underlying type is one (Go `func WithX() func(*T)`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub configures: Option<String>,
    /// Target of the call the body consists of when it passes the receiver and
    /// every parameter on, in order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub forwards_to: Option<String>,
    /// A method whose provider could not tell whether it implements an
    /// interface, because the interface may be in a unit it did not read: the
    /// host settles it from the interfaces of the language.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// The top-level statements of the body, in source order (capability
    /// `steps`); a function without a body has none. Added in 0.9.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
}

/// One top-level statement of a function body, with the counts of the syntax
/// inside it, closure bodies included. Counts use syntax alone, so every
/// language counts the same shapes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Step {
    /// The whole statement, a compound statement with its block.
    pub span: Span,
    pub kind: StepKind,
    /// Binary arithmetic, bitwise and shift operators, compound assignments,
    /// increments and decrements, and unary minus and bitwise complement;
    /// not comparisons, logical operators, plain assignment or dereference.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub operators: u32,
    /// Index and slice expressions; not the instantiation of a generic.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub indexing: u32,
    /// Number, string, character and byte literals, and one per composite
    /// literal (a struct, array or slice value written out).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub literals: u32,
    /// The calls in the step in source order, conversions and builtins left
    /// out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub calls: Vec<StepCall>,
    /// Statements strictly inside the step, counted as `statements` counts.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub nested: u32,
    /// `if`: no `else`, and a body that only jumps, as `guard` of a `flow` entry.
    #[serde(default, skip_serializing_if = "is_false")]
    pub guard: bool,
}

/// A call in a step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StepCall {
    /// The callee, qualified, without arguments. Go: `importpath.Func`,
    /// `importpath.Type.Method` (pointer stripped; `error.Error`; `.Method` on a
    /// type parameter or unnamed type), `importpath.Var` for a function value of
    /// another package, else as written. Rust: a path as written (`foo::bar`,
    /// `tracing::info!`), a method as `.method`. Empty when it has no name.
    pub name: String,
    /// The identifier that names the callee, as the `site` of the `calls` edge
    /// to a project callee is.
    pub site: Span,
}

/// What kind of statement a step is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum StepKind {
    /// An assignment or definition with a value, a `let` with an initializer,
    /// an increment.
    Assign,
    /// A declaration without a value: Go `var x T`, `const`, `type`; Rust
    /// `let x;`.
    Declare,
    /// A statement run for its effect: an expression, a macro, a channel send.
    Call,
    /// `return`, and the tail expression of a Rust body that is not itself an
    /// `if`, `match`, loop or block.
    Return,
    /// `break`, `continue`, `goto`.
    Jump,
    /// Go `defer` and `go`.
    Defer,
    /// A conditional, with its `else` chain.
    If,
    /// `switch`, type switch, `select`, `match`.
    Switch,
    /// Every loop form.
    Loop,
    /// A bare or labeled block, `unsafe`.
    Block,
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Flow {
    pub kind: FlowKind,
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
    /// `if`: no `else`, and a body that only jumps (`return`, `break`,
    /// `continue`, `panic`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub guard: bool,
}

/// Normalized control-flow construct, the same for every language.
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
}

/// What a function body does that a rule may flag; the same kinds for every
/// language, each only where the language has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    /// Go: a call of the builtin `panic`. Rust: the `panic!`, `unreachable!`,
    /// `todo!` and `unimplemented!` macros (the detail names the macro).
    Panic,
    /// Rust: a `.unwrap()` or `.expect(..)` call on any receiver (the detail
    /// names the method).
    Unwrap,
    /// Go: `==` or `!=` where one operand has type `error` and the other is
    /// not nil (the detail is the operand text).
    ErrorCompare,
    /// Go: a type assertion or type switch on an `error` value.
    ErrorAssert,
    /// Go: `fmt.Errorf` given an `error` argument whose format has no `%w`
    /// (the detail is the verb used).
    ErrorfUnwrapped,
}

/// A test symbol and the symbols it exercises.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct TestCase {
    pub symbol: String,
    /// Depth of nested sub-tests.
    pub nesting: u32,
    pub style: TestStyle,
    /// Symbols the test calls or references, as edge targets.
    pub targets: Vec<String>,
}

/// How a test enumerates its cases: one body over a data table, or separate scenarios.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum TestStyle {
    Table,
    Scenario,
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
