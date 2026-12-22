//! The natives the host observes, one row for each field of each subject the
//! builder makes: the registry the rules' reads are checked against.

use lighthouse_model::ucm::Capability;
use lighthouse_spec::{AttributeSubject, Languages, Native, NativeKind, Observer};
use serde_json::Value;

/// The meaning of a field with no standard behind it: identity, position,
/// layout, or an object of Lighthouse.
const DEFINED: &str = "Lighthouse: identity, position, layout or its own object";

/// The citation of a native that does not meet the criteria of where a value
/// belongs: none defines it as it is.
const PENDING: &str = "none yet: does not meet `Where a value belongs` (docs/rule-pipeline.md)";

const DOCUMENT_SYMBOL: &str = "LSP 3.17, DocumentSymbol";
const LANGUAGE_ID: &str = "LSP 3.17, TextDocumentItem.languageId";
const COMMENTS: &str = "go/ast, File.Comments";
const MODULES: &str =
    "The Go Programming Language Specification, Package clause; The Rust Reference, Modules";
const TESTS: &str = "`go help test`; The Rust Reference, Testing attributes";
const GENERATED: &str = "https://go.dev/s/generatedcode; GitHub Docs, linguist-generated";
const IMPLEMENTATION: &str = "The Go Programming Language Specification, Interface types; \
    The Rust Reference, Trait implementations; LSP 3.17, textDocument/implementation";

/// ESLint reports a directive for a rule that is not defined, and a lint
/// message names the rule it is about as `ruleId`.
const UNKNOWN_RULE: &str = "https://eslint-community.github.io/eslint-plugin-eslint-comments/rules/no-unknown-disable.html";
const RULE_ID: &str = "https://eslint.org/docs/latest/integrate/nodejs-api#-lintmessage-type";

/// Every native of the host.
pub(super) const HOST: &[HostNative] = &[
    row(
        AttributeSubject::Symbol,
        "id",
        r#"{"type":"string"}"#,
        "the id of the declaration, `<module>::<name>#<kind>`",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "qualified_name",
        r#"{"type":"string"}"#,
        "the id without its kind, `<module>::<name>`: what code writes to name the declaration",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "name",
        r#"{"type":"string"}"#,
        "the declared name",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "name_key",
        r#"{"type":"string"}"#,
        "the `words` of the name joined by `_`",
        "Butler et al. 2011, Improving the tokenisation of identifier names (ECOOP)",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Symbol,
        "kind",
        r#"{"type":"string"}"#,
        "`function`, `method`, `type`, `field`, `variant`, `const`, `var`, `interface` or `test`",
        "LSP 3.17, SymbolKind",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "visibility",
        r#"{"type":"string"}"#,
        "`public`, `private`, or `internal` for a declaration visible only inside the project",
        "The Go Programming Language Specification, Exported identifiers; The Rust Reference, Visibility and privacy",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "owner_kind",
        r#"{"type":"string"}"#,
        "the kind of the owning declaration, empty without one",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "owner_visibility",
        r#"{"type":"string"}"#,
        "the visibility of the owning declaration, empty without one",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "owner_key",
        r#"{"type":"string"}"#,
        "the id of the owner; for a method whose owner the project does not declare, the owner path its id writes; empty otherwise",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "file",
        r#"{"type":"string"}"#,
        "the path of the declaring file",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "file_stem",
        r#"{"type":"string"}"#,
        "the name of the declaring file without its extension and without what its language reads as no part of the name (Go's build constraint suffixes; `_test` stays). In addition, a Go file a `//go:build` line limits loses its last word when another limited file of its directory has the shorter stem (`enter_other.go` beside `enter_arm64.go` is `enter`)",
        "`go help buildconstraint` (build constraints in file names)",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "module",
        r#"{"type":"string"}"#,
        "the module the declaration belongs to",
        MODULES,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "language",
        r#"{"type":"string"}"#,
        "the language the declaration is analyzed as",
        LANGUAGE_ID,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "module_forms",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the spellings of the module name, each with its key",
        PENDING,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "test",
        r#"{"type":"boolean"}"#,
        "whether the declaration is part of a test",
        TESTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "file_test",
        r#"{"type":"boolean"}"#,
        "whether the declaring file is a test file",
        TESTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "generated",
        r#"{"type":"boolean"}"#,
        "whether the declaring file is generated",
        GENERATED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "declaration",
        r#"{"type":"boolean"}"#,
        "whether it is a declaration of a file or a type: a type, interface, constant, variable, function or method with no owner, or a method, constant or variable of a type; not the body of a module, a member of an interface or a declaration inside a function",
        "The Go Programming Language Specification, Declarations and scope (TopLevelDecl)",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "implementation",
        r#"{"type":"boolean"}"#,
        "whether the method implements one a trait or interface declares",
        IMPLEMENTATION,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "line",
        r#"{"type":"integer"}"#,
        "the first line of the declaration",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "col",
        r#"{"type":"integer"}"#,
        "the first column of the declaration",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "pos",
        r#"{"type":"integer"}"#,
        "the line and column as one orderable number",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "end_line",
        r#"{"type":"integer"}"#,
        "the last line of the declaration",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "documented",
        r#"{"type":"boolean"}"#,
        "whether the declaration has a doc comment",
        "go/ast, FuncDecl.Doc; rustdoc, doc comments",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "doc",
        r#"{"type":"string"}"#,
        "the doc comment text",
        "go/ast, FuncDecl.Doc; rustdoc, doc comments",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "span",
        r#"{"type":"object","properties":{"file":{"type":"string"},"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the file and the start and end of the declaration",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "words",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the name split at `_` and `-`, between a lower-case letter and an upper-case one, and before the last of a run of capitals that a lower-case letter follows, each word in lower case; a departure from the publication: digits and words written in one case are not split",
        "Butler et al. 2011, Improving the tokenisation of identifier names (ECOOP)",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Symbol,
        "type",
        r##"{"type":"object","properties":{"index":{"type":"integer"},"known":{"type":"boolean"},"text":{"type":"string"},"symbol":{"type":"string"},"exported":{"type":"boolean"},"definition":{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}},"additionalProperties":false}"##,
        "the declared type of a field, parameter or variable, and of a type declaration the type it is declared as; `definition` is the declaration of the project it names, null when there is none",
        "LSP 3.17, textDocument/typeDefinition; go/types, Signature",
        NativeKind::Observation,
    )
    .revised(4),
    row(
        AttributeSubject::Symbol,
        "params",
        r##"{"type":"array","items":{"type":"object","properties":{"index":{"type":"integer"},"known":{"type":"boolean"},"text":{"type":"string"},"symbol":{"type":"string"},"exported":{"type":"boolean"},"definition":{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}},"additionalProperties":false}}"##,
        "the parameters of a function, each as a typed symbol",
        "LSP 3.17, textDocument/typeDefinition; go/types, Signature",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "results",
        r##"{"type":"array","items":{"type":"object","properties":{"index":{"type":"integer"},"known":{"type":"boolean"},"text":{"type":"string"},"symbol":{"type":"string"},"exported":{"type":"boolean"},"definition":{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}},"additionalProperties":false}}"##,
        "the results of a function, each as a typed symbol",
        "LSP 3.17, textDocument/typeDefinition; go/types, Signature",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "users",
        r#"{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"test":{"type":"boolean"},"caller":{"type":"boolean"},"takes":{"type":"boolean"}},"additionalProperties":false}}"#,
        "the declarations that use this one, as `uses` does, or take it as a parameter, ascending by `id`; `test`: whether the user is test code; `caller`: whether it is one of the `callers`; `takes`: whether a parameter of it is of this type, behind pointers, references and aliases, as `params[].symbol` names it",
        "LSP 3.17, textDocument/references and textDocument/typeDefinition",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "optional",
        r#"{"type":"boolean"}"#,
        "whether a field may be left out where its type is built, as `docs/plugin-protocol.md` lists for each language; false for any other kind",
        "Go spec, The zero value; TypeScript handbook, Optional Properties; Python dataclasses, default values; serde, `default`",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "callers",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the distinct symbols that call this one by a resolved call; guessed calls and the symbol itself are left out",
        "LSP 3.17, callHierarchy",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "callees",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the distinct symbols this one calls by a resolved call; guessed calls and the symbol itself are left out",
        "LSP 3.17, callHierarchy",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "references",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the distinct symbols that read, write or name as a type this one, guessed uses included; calls and the symbol itself are left out, so this is not the inverse of `uses`",
        "LSP 3.17, textDocument/references",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "uses",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the distinct symbols this one calls, reads, writes or names as a type; guessed uses and the symbol itself are left out, so this is not the inverse of `references`",
        "LSP 3.17, textDocument/references",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "members",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the members of a type",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "implementers",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the types that implement an interface",
        IMPLEMENTATION,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "owner",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the declaration that owns this one, null without one",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "prev",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the sibling declared before this one in its file",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "next",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the sibling declared after this one in its file",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "func",
        r##"{"oneOf":[{"$ref":"#/$defs/function"},{"type":"null"}]}"##,
        "the function view of the declaration: its function attributes with the symbol's",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "metrics",
        r#"{"type":"object","properties":{"lines":{"type":"integer"},"statements":{"type":"integer"},"cyclomatic":{"type":"integer"},"cognitive":{"type":"integer"},"depth":{"type":"integer"},"params":{"type":"integer"},"results":{"type":"integer"},"fan_in":{"type":"integer"},"fan_out":{"type":"integer"},"measured":{"type":"boolean"}},"additionalProperties":false}"#,
        "size and complexity measures of the body, with `measured` telling whether an analyzer made them; `fan_in` and `fan_out` count direct calls among the functions and methods of its module, `fan_in` without calls from test code",
        "McCabe 1976, A Complexity Measure; Campbell 2018, Cognitive Complexity (SonarSource); Henry and Kafura 1981, Software Structure Metrics Based on Information Flow; ESLint, max-lines-per-function, max-statements, max-depth and max-params",
        NativeKind::Measure,
    )
    .revised(3),
    row(
        AttributeSubject::Symbol,
        "unit",
        r#"{"type":["object","null"],"properties":{"lines":{"type":"integer"},"statements":{"type":"integer"},"cyclomatic":{"type":"integer"},"cognitive":{"type":"integer"},"helpers":{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"}},"additionalProperties":false}},"caller":{"type":["object","null"],"properties":{"id":{"type":"string"},"name":{"type":"string"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the measures of the declaration with the helpers only it calls",
        PENDING,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "tests",
        r#"{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"syntactic":{"type":"boolean"}},"additionalProperties":false}}"#,
        "the tests whose name credits them to the declaration, by the naming convention of the language, each with its `id` and whether it was read from its source alone (`syntactic`)",
        PENDING,
        NativeKind::Observation,
    )
    .revised(2)
    .measured("2026-12-22, a CEL form that compares each declaration with the test names of its module (variants not even excluded), against the native, medians of 5 full checks on minivm, cel and lighthouse: time +0.3%, +13.1% and +0.9%, rules time +0.7%, +19.0% and +0.5%, over the 5% limit on cel (again +5.5% and +6.6% on a loaded machine)"),
    row(
        AttributeSubject::Symbol,
        "type_references",
        r#"{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"line":{"type":"integer"}},"additionalProperties":false}}"#,
        "every reference of the declaration to a type of the project, each with the `id` of the type and the `line` it is named on, in source order, whatever the kind of the reference (constructing a class is a call in TypeScript and Python). A type that only the signature names is in `params` and `results`; not every provider repeats it here",
        "CodeQL, TypeAccess",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "constructs",
        r#"{"type":"boolean"}"#,
        "whether the function takes no receiver and its result is a type its own module declares, bare or in what the language wraps a result in (Go `*T` and `(T, error)`; Rust `Option<T>`, `Result<T, E>` and `Self`; TypeScript a nullable type and the awaited type of an async function; Python `Optional`, a union with `None`, and `Self` on a class or static method), or it is what the language itself calls to initialise an instance (TypeScript `constructor`, Python `__init__`); false for any other kind. A Rust associated function counts only when it returns its own type, while a TypeScript static method and a Python class or static method count for any type of their module",
        "go/doc, Type.Funcs (\"functions returning this type\"); ECMA-262, class constructors; The Python Language Reference, object.__init__",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "load_after",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the declarations of its file, or of its class body, that must be bound above it, each with its `id` and `pos`: what the code it runs as the file loads uses, and what every function that code calls uses, to any depth; empty in a language that does not order its declarations",
        "ECMA-262, Cyclic Module Records; The Python Language Reference, Execution model",
        NativeKind::Closure,
    ),
    row(
        AttributeSubject::Symbol,
        "load_before",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the declarations and the top-level code of its file that need it bound as the file loads, by the same relation as `load_after`, each with its `id` (empty for top-level code) and `pos`; empty in a language that does not order its declarations",
        "ECMA-262, Cyclic Module Records; The Python Language Reference, Execution model",
        NativeKind::Closure,
    ),
    row(
        AttributeSubject::Symbol,
        "homonyms",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the declarations of the same name in other modules",
        PENDING,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "split",
        r#"{"type":"object","properties":{"share":{"type":"number"},"home":{"type":"string"},"home_methods":{"type":"integer"},"methods":{"type":"integer"}},"additionalProperties":false}"#,
        "how the methods of the type split across files",
        PENDING,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "call_cycle",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the ids of the symbols in its strongly connected component of the project call graph, ascending, when there are two or more or it calls itself; empty otherwise",
        "Tarjan 1972, Depth-first search and linear graph algorithms; LLVM CallGraphSCCPass (mutual recursion as a call-graph SCC)",
        NativeKind::Closure,
    ),
    row(
        AttributeSubject::Function,
        "forwards_to",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the symbol the body only forwards its work to (one call whose result it returns, or one read for a variable), as the provider resolves it; null when there is none",
        "Fowler, Refactoring, Middle Man and Inline Function; the forwards_to of the provider's function summary (ucm/function.rs)",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Function,
        "statements",
        r#"{"type":"integer"}"#,
        "the number of statements in the body, case clauses counted as statements",
        "ESLint, max-statements",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Function,
        "top_level",
        r#"{"type":"integer"}"#,
        "the statements at the top level of the body",
        "go/ast, BlockStmt.List",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Function,
        "max_nesting",
        r#"{"type":"integer"}"#,
        "the deepest nesting level of the body, a flat body being 0; the body of a closure is one level deeper",
        "ESLint, max-depth",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Function,
        "tokens",
        r#"{"type":"integer"}"#,
        "the number of leaf tokens of the body",
        "The lexical grammar of each language (Go specification, Tokens; Rust Reference, Tokens; ECMA-262, Lexical Grammar)",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Function,
        "flow",
        r#"{"type":"array","items":{"type":"object","properties":{"kind":{"type":"string","enum":["if","else-if","else","switch","loop","catch","jump","logic","recursion","assert"]},"nesting":{"type":"integer"},"arms":{"type":"integer"},"operators":{"type":"integer"},"returning":{"type":"boolean"},"then":{"type":"string","enum":["","return","break","continue","goto","throw","call"]},"to":{"type":"object","properties":{"name":{"type":"string"},"qualified_name":{"type":"string"}},"additionalProperties":false},"condition":{"type":"string","enum":["","comparison","value"]}},"additionalProperties":false}}"#,
        "the control-flow constructs of the body in source order, as `docs/plugin-protocol.md` maps each syntax: the `kind`, the number of nesting constructs around it (`nesting`), the non-default `arms` of a switch, the `operators` of a run of boolean operators, and whether every arm of a switch is a single return (`returning`). For an `if` or `else-if` without `else` whose body is one statement, `then` is that statement when it is a `return`, `break`, `continue`, `goto`, `throw` (what raises: `throw`, `raise`, the `panic` of Go and Rust) or `call`, else empty, and `to` (`name`, `qualified_name`) what a `call` calls or a `throw` throws or constructs, both empty when it is no name. `condition` of an `if` or `else-if` is `comparison` when every operand of its `and` and `or` compares or negates and `value` when one is a value tested as it stands, empty for other constructs. `returning` and `condition` are Lighthouse's additions to the cited sources",
        "Campbell 2018, Cognitive Complexity (SonarSource), appendix B; McCabe 1976, A Complexity Measure; ESTree, IfStatement; The Go Programming Language Specification, If statements, Comparison operators; The Python Language Reference, The assert statement, Truth Value Testing",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Function,
        "body",
        r#"{"type":["object","null"],"properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the range of the body of a function, method or test, delimiters included, as the parser states it, the end exclusive; a body without delimiters is the range of its statements or expression. Null without a body",
        "LSP 3.17, Range; go/ast, FuncDecl.Body; ESTree, Function.body",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Symbol,
        "calls",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the calls the symbol holds (a function or a test), in source order, one for each place, each with the `id`, `kind`, `arguments` and `enclosing` of a reference and the `id`, `name` and `qualified_name` of its `to` (the place, the resolution and the rest of `to` are those of `select: reference`). The calls of a closure written inside it are its own; empty for any other kind",
        "CodeQL Go library, CallExpr",
        NativeKind::Observation,
    )
    .gated(Capability::Calls)
    .revised(2),
    row(
        AttributeSubject::File,
        "path",
        r#"{"type":"string"}"#,
        "the path of the file",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "language",
        r#"{"type":"string"}"#,
        "the language the file is analyzed as",
        LANGUAGE_ID,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "test",
        r#"{"type":"boolean"}"#,
        "whether the file is a test file",
        TESTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "generated",
        r#"{"type":"boolean"}"#,
        "whether the file is generated",
        GENERATED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "lines",
        r#"{"type":"integer"}"#,
        "the number of lines",
        "ESLint, max-lines",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::File,
        "functions",
        r#"{"type":"integer"}"#,
        "the number of functions and methods",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "symbols",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols declared in the file, in order",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::File,
        "comments",
        r##"{"type":"array","items":{"$ref":"#/$defs/comment"}}"##,
        "the comments of the file",
        COMMENTS,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::File,
        "text",
        r#"{"type":"string"}"#,
        "the text of the file",
        "LSP 3.17, TextDocumentItem.text",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "directives",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the suppression directives of the file, judged after the rules",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::File,
        "pair",
        r#"{"type":["object","null"],"properties":{"base":{"type":"string"},"expected":{"type":"string"},"found":{"type":"string"},"sourced":{"type":"boolean"}},"additionalProperties":false}"#,
        "the source file a test file is named after",
        PENDING,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "path",
        r#"{"type":"string"}"#,
        "the path of the module",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "name",
        r#"{"type":"string"}"#,
        "the name of the module",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "language",
        r#"{"type":"string"}"#,
        "the language of the module",
        LANGUAGE_ID,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "test_of",
        r#"{"type":"string"}"#,
        "the module this one tests, empty otherwise",
        "`go help test` (package x_test)",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "files",
        r#"{"type":"integer"}"#,
        "the number of files",
        MODULES,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "lines",
        r#"{"type":"integer"}"#,
        "the lines from the first to the last declaration in each of its files, summed: the length of a file is not part of the code model",
        "ESLint, max-lines",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Module,
        "dependents",
        r#"{"type":"integer"}"#,
        "the number of production modules that import it, examples not counted; the metric counts classes, this counts modules",
        "Martin 1994, OO Design Quality Metrics (afferent couplings)",
        NativeKind::Measure,
    ),
    row(
        AttributeSubject::Module,
        "declares",
        r#"{"type":"integer"}"#,
        "the number of declarations",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "children",
        r#"{"type":"integer"}"#,
        "the number of child modules",
        MODULES,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "symbols",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols of the module",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "types",
        r#"{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"},"file":{"type":"string"},"line":{"type":"integer"},"methods":{"type":"integer"},"public_methods":{"type":"integer"},"lcom4":{"type":"integer"},"groups":{"type":"array","items":{"type":"array","items":{"type":"string"}}}},"additionalProperties":false}}"#,
        "the types of the module",
        PENDING,
        NativeKind::Measure,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "parent",
        r##"{"type":["object","null"],"properties":{"path":{"type":"string"},"sole_user":{"type":"boolean"},"reaches":{"type":"array","items":{"$ref":"#/$defs/symbol"}},"called":{"type":"boolean"}},"additionalProperties":false}"##,
        "how the parent module uses it",
        PENDING,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "imports",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the distinct import paths the files of the module write, ascending",
        "Go `go list -json` (Imports); Rust `use` paths as the provider resolves them",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Module,
        "tests",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the modules holding tests whose tested module (its test_of, else itself) is this module or holds it, ascending",
        "Go `go list -json` (TestGoFiles, XTestGoFiles); Rust `#[cfg(test)]` modules",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Reference,
        "kind",
        r#"{"type":"string"}"#,
        "the kind of the reference: `call`, `read`, `write`, `type` or `import`",
        "CodeQL Go library, CallExpr and TypeExpr; LSP 3.17, DocumentHighlightKind; The Go Programming Language Specification, Import declarations",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Reference,
        "resolution",
        r#"{"type":"string"}"#,
        "how the target was found: `semantic` from type information, `syntactic` from names and imports alone, `heuristic` a guess among candidates, `unresolved` a name written that nothing denotes. The source defines the difference between compile-time information and text search with syntax-level heuristics; `heuristic` and `unresolved` are our own division of the latter",
        "Sourcegraph documentation, Precise and Search-based code navigation (docs.sourcegraph.com, code_navigation)",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Reference,
        "from",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"object","properties":{"kind":{"const":"module"},"id":{"type":"string"},"module":{"type":"string"},"name":{"type":"string"},"qualified_name":{"type":"string"},"external":{"type":"boolean"}}}]}"##,
        "the declaration that holds the place, a symbol with the fields the check reads of one; at the top level of a file the module, `{kind: module, id, module, name, qualified_name, external}`, never null",
        "CodeQL Go library, AstNode.getEnclosingFunction and CallExpr.getTarget",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Reference,
        "to",
        r#"{"type":["object","null"]}"#,
        "the node the reference names, `{kind, id, module, name, qualified_name, external}`: `kind` is `symbol` or `module` for a declaration of the project, empty when nothing in the project resolves it, with `module` what leads its `::` path and `name` what ends it, and `external` as the provider stated",
        "CodeQL Go library, AstNode.getEnclosingFunction and CallExpr.getTarget",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Reference,
        "id",
        r#"{"type":"string"}"#,
        "`<from>#<kind>#<qualified_name>#<n>`, `n` counting equal ones in the holder; a module holds by the path of its file",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Reference,
        "arguments",
        r#"{"type":"array","items":{"type":"object","properties":{"constant":{"type":"boolean"},"function":{"type":"boolean"},"parameter":{"type":"string"}},"additionalProperties":false}}"#,
        "the arguments of a call, in order: whether each is a compile-time constant or a literal (Go states named constants too), whether it is a function literal, and `parameter`, the name of the callee's parameter it is bound to as the declaration spells it (a variadic one's repeats), absent where the provider does not resolve the callee or the argument binds no single named parameter; those of the calls that call it join a curried call (`f(a)(b)`); empty for any other kind",
        "CodeQL Go library, CallExpr.getAnArgument; Roslyn, IArgumentOperation.Parameter",
        NativeKind::Observation,
    )
    .gated(Capability::Calls)
    .revised(2),
    row(
        AttributeSubject::Reference,
        "enclosing",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the calls whose function-literal argument contains the place, innermost first, each with its `id`, its `kind` and the `name` and `qualified_name` of its `to`; one for each place a call is written; of the enclosing nodes, the calls that hold the place inside a function-literal argument",
        "golang.org/x/tools/go/ast/inspector, `Cursor.Enclosing` (\"an iterator over the nodes enclosing the current current node, starting with the Cursor itself\")",
        NativeKind::Observation,
    )
    .gated(Capability::Calls),
    row(
        AttributeSubject::Reference,
        "file",
        r#"{"type":"string"}"#,
        "the path of the file the reference stands in",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Reference,
        "line",
        r#"{"type":"integer"}"#,
        "the line of the identifier that names the target",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Reference,
        "col",
        r#"{"type":"integer"}"#,
        "the column of the identifier that names the target",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "file",
        r#"{"type":"string"}"#,
        "the path of the file",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "text",
        r#"{"type":"string"}"#,
        "the text",
        COMMENTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "line",
        r#"{"type":"integer"}"#,
        "the first line",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "end_line",
        r#"{"type":"integer"}"#,
        "the last line",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "col",
        r#"{"type":"integer"}"#,
        "the first column",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "standalone",
        r#"{"type":"boolean"}"#,
        "whether nothing precedes it on its line",
        COMMENTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "before",
        r#"{"type":"string"}"#,
        "the text before it on its line",
        COMMENTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "generated",
        r#"{"type":"boolean"}"#,
        "whether the file is generated",
        GENERATED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "attached",
        r#"{"type":"boolean"}"#,
        "whether its provider states that it is the documentation of a declaration",
        "go/ast, CommentGroup; rustdoc, doc comments",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "directive",
        r#"{"type":"boolean"}"#,
        "whether it is an instruction to a tool: its first line, after slashes and spaces, begins `go:`, `+build`, `nolint`, `lint:`, `lighthouse:`, `#!` or `Code generated`",
        "`go doc cmd/compile` (compiler directives); `go help buildconstraint` (`+build`); golangci-lint, the `nolint` directive; Staticcheck, `//lint:ignore`",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "banner",
        r#"{"type":"boolean"}"#,
        "whether it is a banner",
        PENDING,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "top",
        r#"{"type":"boolean"}"#,
        "whether it starts on the first line",
        COMMENTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "gap",
        r#"{"type":"integer"}"#,
        "the number of lines between it and the next declaration when all of them are blank, else 0",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "blank",
        r#"{"type":"object","properties":{"file":{"type":"string"},"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the span of the blank lines `gap` counts, after the comment",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Comment,
        "next",
        r#"{"type":"string"}"#,
        "the id of the declaration after it",
        COMMENTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "next_name",
        r#"{"type":"string"}"#,
        "the name of the declaration after it",
        COMMENTS,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Comment,
        "span",
        r#"{"type":"object","properties":{"file":{"type":"string"},"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the file and the start and end",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Event,
        "kind",
        r#"{"type":"string"}"#,
        "`error-compare`: `==` or `!=` between an operand of type `error` and one that is not `nil`, or a `switch` on an error with such a case. `error-assert`: a type assertion or a type switch on an error. `error-format`: a call of `fmt.Errorf` with a constant format, without argument indexes, that formats at least one argument implementing `error`",
        "The Go Programming Language Specification, Comparison operators, Type assertions, Type switches; package fmt, Errorf",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Event,
        "detail",
        r#"{"type":"string"}"#,
        "the text of the compared error, of the asserted type or of the switched operand; for `error-format`, the verbs its error arguments are formatted with, in order, joined by a space",
        "The Go Programming Language Specification, Operands, Type assertions; package fmt, Printing",
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Event,
        "operands",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the qualified names of the operands of an `error-compare` in source order, for a switch its tag and then its cases other than `nil`; `''` for one that names no package-level variable. Empty when none names one, and for other kinds",
        "go/types, Info.Uses",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Event,
        "asserts_error",
        r#"{"type":["boolean","null"]}"#,
        "whether the one type an `error-assert` asserts implements `error`; null where no one type is asserted: a type switch and the other kinds",
        "The Go Programming Language Specification, Implementing an interface and Type switches",
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Event,
        "line",
        r#"{"type":"integer"}"#,
        "the first line",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Event,
        "end_line",
        r#"{"type":"integer"}"#,
        "the last line",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Event,
        "col",
        r#"{"type":"integer"}"#,
        "the first column",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Event,
        "end_col",
        r#"{"type":"integer"}"#,
        "the last column",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Event,
        "func",
        r##"{"$ref":"#/$defs/function"}"##,
        "the function it happens in",
        DOCUMENT_SYMBOL,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Rule,
        "name",
        r#"{"type":"string"}"#,
        "the id of the rule",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "kind",
        r#"{"type":"string"}"#,
        "the kind of document",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "pack",
        r#"{"type":"string"}"#,
        "the pack the name puts it in",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "labels",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the labels of the document",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "uid",
        r#"{"type":"string"}"#,
        "the stable id of the document",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "file",
        r#"{"type":"string"}"#,
        "the file the document is written in",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "line",
        r#"{"type":"integer"}"#,
        "the line it starts at",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Rule,
        "conflicts",
        r#"{"type":"array","items":{"type":"object","properties":{"with":{"type":"array","items":{"type":"string"}},"kind":{"type":"string"},"basis":{"type":"string"},"witness":{"type":"object"},"resolved":{"type":"boolean"},"names":{"type":"array","items":{"type":"string"}},"uids":{"type":"array","items":{"type":"string"}}},"additionalProperties":false}}"#,
        "what the rule is proven to contradict",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Rule,
        "candidates",
        r#"{"type":"array","items":{"type":"object","properties":{"with":{"type":"array","items":{"type":"string"}},"kind":{"type":"string"},"basis":{"type":"string"},"witness":{"type":"object"},"resolved":{"type":"boolean"}},"additionalProperties":false}}"#,
        "the conflicts its examples declare",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "rule",
        r##"{"$ref":"#/$defs/rule"}"##,
        "the rule of the catalog the claim names; absent when the catalog has no such rule",
        UNKNOWN_RULE,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "rule_id",
        r#"{"type":"string"}"#,
        "the id of the rule the claim names, as written",
        RULE_ID,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "rule_ids",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "every id the directive names, as written",
        RULE_ID,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "reason",
        r#"{"type":"string"}"#,
        "the reason given",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "marker",
        r#"{"type":"string"}"#,
        "the marker word, such as `lighthouse:disable-line`",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "form",
        r#"{"type":"string"}"#,
        "the form of the directive",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "used",
        r#"{"type":"boolean"}"#,
        "whether a finding was suppressed by it",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "settled",
        r#"{"type":"boolean"}"#,
        "whether the engine has judged it",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "range",
        r#"{"type":"boolean"}"#,
        "whether it opens a range",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "closes",
        r#"{"type":"boolean"}"#,
        "whether it closes a range",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "line",
        r#"{"type":"integer"}"#,
        "the line it is on",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "snippet",
        r#"{"type":"string"}"#,
        "what identifies it between runs",
        DEFINED,
        NativeKind::Observation,
    ),
    row(
        AttributeSubject::Directive,
        "place",
        r#"{"type":"object","properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "where a finding about it is reported",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "extent",
        r#"{"type":"object","properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the whole directive",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "rule_extent",
        r#"{"type":"object","properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the span of one rule's id in the directive with its separator; the whole directive when it names one rule",
        DEFINED,
        NativeKind::Observation,
    )
    .revised(2),
];

/// One row of the table.
pub(super) struct HostNative {
    subject: AttributeSubject,
    field: &'static str,
    description: &'static str,
    /// The JSON Schema of the value, as JSON text.
    schema: &'static str,
    version: u32,
    citation: &'static str,
    kind: NativeKind,
    /// What the provider must be able to do for the value to exist.
    capability: Option<Capability>,
    /// The measurement behind the cost exception of a value CEL computes.
    measured: Option<&'static str>,
}

impl HostNative {
    /// The row, for providers that declare `capability`.
    const fn gated(mut self, capability: Capability) -> Self {
        self.capability = Some(capability);
        self
    }

    /// The row, kept in the host although CEL computes it: `measurement`
    /// says why.
    const fn measured(mut self, measurement: &'static str) -> Self {
        self.measured = Some(measurement);
        self
    }

    /// The row at `version`: its schema changed.
    const fn revised(mut self, version: u32) -> Self {
        self.version = version;
        self
    }
}

/// The table as natives.
pub(super) fn natives() -> Vec<Native> {
    HOST.iter()
        .map(|row| Native {
            subject: row.subject,
            field: row.field.to_owned(),
            description: row.description.to_owned(),
            schema: serde_json::from_str::<Value>(row.schema).unwrap_or(Value::Null),
            version: row.version,
            // A directive is read from a comment, which only a language that
            // declares its comment syntax has.
            capability: row.capability.or_else(|| {
                (row.subject == AttributeSubject::Directive).then_some(Capability::Comments)
            }),
            languages: Languages::All,
            citation: row.citation.to_owned(),
            kind: row.kind,
            measured: row.measured.map(str::to_owned),
            by: Observer::Host,
        })
        .collect()
}

const fn row(
    subject: AttributeSubject,
    field: &'static str,
    schema: &'static str,
    description: &'static str,
    citation: &'static str,
    kind: NativeKind,
) -> HostNative {
    HostNative {
        subject,
        field,
        description,
        schema,
        version: 1,
        citation,
        kind,
        capability: None,
        measured: None,
    }
}
