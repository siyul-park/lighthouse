//! The natives the host observes, one row for each field of each subject the
//! builder makes: the registry the rules' reads are checked against.

use lighthouse_model::ucm::Capability;
use lighthouse_spec::{AttributeSubject, Languages, Native, Observer};
use serde_json::Value;

/// The meaning of a field with no standard behind it: this repository's own
/// definition.
const DEFINED: &str = "docs/rules/attributes.md";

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
    ),
    row(
        AttributeSubject::Symbol,
        "qualified_name",
        r#"{"type":"string"}"#,
        "the id without its kind, `<module>::<name>`: what code writes to name the declaration",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "name",
        r#"{"type":"string"}"#,
        "the declared name",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "name_key",
        r#"{"type":"string"}"#,
        "the name folded for comparison across naming styles",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "kind",
        r#"{"type":"string"}"#,
        "the kind of declaration, such as function, struct or interface",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "visibility",
        r#"{"type":"string"}"#,
        "`public` or `private`",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "owner_kind",
        r#"{"type":"string"}"#,
        "the kind of the owning declaration, empty without one",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "owner_visibility",
        r#"{"type":"string"}"#,
        "the visibility of the owning declaration, empty without one",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "owner_key",
        r#"{"type":"string"}"#,
        "the key of the owner's name, empty without an owner",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "file",
        r#"{"type":"string"}"#,
        "the path of the declaring file",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "file_stem",
        r#"{"type":"string"}"#,
        "the stem of the declaring file, as its provider states it",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "module",
        r#"{"type":"string"}"#,
        "the module the declaration belongs to",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "language",
        r#"{"type":"string"}"#,
        "the language the declaration is analyzed as",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "module_forms",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the spellings of the module name, each with its key",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "test_role",
        r#"{"type":"string"}"#,
        "`test-helper`, `fixture`, or empty",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "test",
        r#"{"type":"boolean"}"#,
        "whether the declaration is part of a test",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "file_test",
        r#"{"type":"boolean"}"#,
        "whether the declaring file is a test file",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "generated",
        r#"{"type":"boolean"}"#,
        "whether the declaring file is generated",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "declaration",
        r#"{"type":"boolean"}"#,
        "whether the declaration states a signature without a body",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "implementation",
        r#"{"type":"boolean"}"#,
        "whether the method implements one a trait or interface declares",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "line",
        r#"{"type":"integer"}"#,
        "the first line of the declaration",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "col",
        r#"{"type":"integer"}"#,
        "the first column of the declaration",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "pos",
        r#"{"type":"integer"}"#,
        "the line and column as one orderable number",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "end_line",
        r#"{"type":"integer"}"#,
        "the last line of the declaration",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "documented",
        r#"{"type":"boolean"}"#,
        "whether the declaration has a doc comment",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "doc",
        r#"{"type":"string"}"#,
        "the doc comment text",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "span",
        r#"{"type":"object","properties":{"file":{"type":"string"},"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the file and the start and end of the declaration",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "words",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the words of the name",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "type",
        r#"{"type":"object","properties":{"index":{"type":"integer"},"known":{"type":"boolean"},"text":{"type":"string"},"symbol":{"type":"string"},"exported":{"type":"boolean"}},"additionalProperties":false}"#,
        "the declared type of a field, parameter or variable",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "params",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the parameters of a function, each as a typed symbol",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "results",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the results of a function, each as a typed symbol",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "callers",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols that call this one",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "callees",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols this one calls",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "references",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols that reference this one",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "uses",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols this one uses",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "members",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the members of a type",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "implementers",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the types that implement an interface",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "owner",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the declaration that owns this one, null without one",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "prev",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the sibling declared before this one in its file",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "next",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the sibling declared after this one in its file",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "func",
        r##"{"oneOf":[{"$ref":"#/$defs/function"},{"type":"null"}]}"##,
        "the function view of the declaration: its function attributes with the symbol's",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "metrics",
        r#"{"type":"object","properties":{"lines":{"type":"integer"},"statements":{"type":"integer"},"cyclomatic":{"type":"integer"},"cognitive":{"type":"integer"},"depth":{"type":"integer"},"params":{"type":"integer"},"results":{"type":"integer"},"fan_in":{"type":"integer"},"fan_out":{"type":"integer"},"dispatcher":{"type":"boolean"},"flat_dispatch":{"type":"boolean"},"measured":{"type":"boolean"}},"additionalProperties":false}"#,
        "size and complexity measures of the body, with `measured` telling whether an analyzer made them",
        "McCabe 1976, A complexity measure; Campbell 2018, Cognitive Complexity (SonarSource)",
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "unit",
        r#"{"type":["object","null"],"properties":{"lines":{"type":"integer"},"statements":{"type":"integer"},"cyclomatic":{"type":"integer"},"cognitive":{"type":"integer"},"helpers":{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"}},"additionalProperties":false}},"caller":{"type":["object","null"],"properties":{"id":{"type":"string"},"name":{"type":"string"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the measures of the declaration with the helpers only it calls",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "tests",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the tests that exercise the declaration",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "built",
        r#"{"type":"string"}"#,
        "what the declaration builds, when it is a constructor",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "configures",
        r#"{"type":"string"}"#,
        "what the declaration configures, when it is a setter or option",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "constructor_named",
        r#"{"type":"boolean"}"#,
        "whether the name reads as a constructor",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "param_structs",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the parameters that are structs with their fields",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "role",
        r#"{"type":"string"}"#,
        "the role the declaration plays among its siblings",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "envy",
        r#"{"type":"object","properties":{"target":{"type":"string"},"target_name":{"type":"string"},"count":{"type":"integer"},"member_names":{"type":"array","items":{"type":"string"}},"others":{"type":"array","items":{"type":"string"}},"same_module":{"type":"boolean"},"entry":{"type":"boolean"}},"additionalProperties":false}"#,
        "the other type the method uses more than its own",
        "Lanza and Marinescu 2006, Object-Oriented Metrics in Practice (ATFD, FDP)",
    )
    .revised(4),
    row(
        AttributeSubject::Symbol,
        "file_uses",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the symbols of its own file it uses",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "load_after",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the declarations of its file that must load before it",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "load_before",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the declarations of its file that must load after it",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "homonyms",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the declarations of the same name in other modules",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "placement",
        r#"{"type":"object","properties":{"level":{"type":"string"},"move":{"type":"boolean"},"file":{"type":"object","properties":{"misfiled":{"type":"boolean"},"uses":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "where the declaration belongs by its dependencies",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "receiver_affinity",
        r#"{"type":"object","properties":{"owner":{"type":"string"},"owner_name":{"type":"string"},"callers":{"type":"array","items":{"type":"string"}},"takes_owner_param":{"type":"boolean"},"uses_owner":{"type":"boolean"}},"additionalProperties":false}"#,
        "how much the method uses its receiver against its other inputs",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "split",
        r#"{"type":"object","properties":{"share":{"type":"number"},"home":{"type":"string"},"home_methods":{"type":"integer"},"methods":{"type":"integer"}},"additionalProperties":false}"#,
        "how the methods of the type split across files",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "style_mix",
        r#"{"type":"boolean"}"#,
        "whether the declaration mixes test styles",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Symbol,
        "call_cycle",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the ids of the symbols in its strongly connected component of the project call graph, ascending, when there are two or more or it calls itself; empty otherwise",
        "Tarjan 1972, Depth-first search and linear graph algorithms; LLVM CallGraphSCCPass (mutual recursion as a call-graph SCC)",
    ),
    row(
        AttributeSubject::Function,
        "forwards_to",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the symbol the body only forwards its work to (one call whose result it returns, or one read for a variable), as the provider resolves it; null when there is none",
        "Fowler, Refactoring, Middle Man and Inline Function; the forwards_to of the provider's function summary (ucm/function.rs)",
    ),
    row(
        AttributeSubject::Function,
        "statements",
        r#"{"type":"integer"}"#,
        "the number of statements",
        DEFINED,
    ),
    row(
        AttributeSubject::Function,
        "top_level",
        r#"{"type":"integer"}"#,
        "the statements at the top level of the body",
        DEFINED,
    ),
    row(
        AttributeSubject::Function,
        "max_nesting",
        r#"{"type":"integer"}"#,
        "the deepest nesting of the body",
        DEFINED,
    ),
    row(
        AttributeSubject::Function,
        "tokens",
        r#"{"type":"integer"}"#,
        "the number of tokens of the body",
        DEFINED,
    ),
    row(
        AttributeSubject::Function,
        "branches",
        r#"{"type":"integer"}"#,
        "the number of branches of the control flow",
        DEFINED,
    ),
    row(
        AttributeSubject::Function,
        "manual_assertions",
        r#"{"type":"integer"}"#,
        "the assertions written by hand in a test body",
        DEFINED,
    ),
    row(
        AttributeSubject::Function,
        "calls",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the calls the function holds, in source order, one for each place: a reference as `select: reference` reads it, `from` left out. The calls of a closure written inside it are its own",
        DEFINED,
    )
    .gated(Capability::Calls),
    row(
        AttributeSubject::Test,
        "nesting",
        r#"{"type":"integer"}"#,
        "the nesting depth of the test case",
        DEFINED,
    ),
    row(
        AttributeSubject::Test,
        "style",
        r#"{"type":"string"}"#,
        "`table` or `scenario`",
        DEFINED,
    ),
    row(
        AttributeSubject::Test,
        "target_count",
        r#"{"type":"integer"}"#,
        "the number of targets the test names",
        DEFINED,
    ),
    row(
        AttributeSubject::Test,
        "targets",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the targets the test names",
        DEFINED,
    ),
    row(
        AttributeSubject::Symbol,
        "owned",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"null"}]}"##,
        "the symbol the test belongs to by its name",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::File,
        "path",
        r#"{"type":"string"}"#,
        "the path of the file",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "language",
        r#"{"type":"string"}"#,
        "the language the file is analyzed as",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "test",
        r#"{"type":"boolean"}"#,
        "whether the file is a test file",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "generated",
        r#"{"type":"boolean"}"#,
        "whether the file is generated",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "lines",
        r#"{"type":"integer"}"#,
        "the number of lines",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "functions",
        r#"{"type":"integer"}"#,
        "the number of functions and methods",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "symbols",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols declared in the file, in order",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::File,
        "comments",
        r##"{"type":"array","items":{"$ref":"#/$defs/comment"}}"##,
        "the comments of the file",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::File,
        "line_widths",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the width of each line",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "directives",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the suppression directives of the file, judged after the rules",
        DEFINED,
    ),
    row(
        AttributeSubject::File,
        "pair",
        r#"{"type":["object","null"],"properties":{"base":{"type":"string"},"expected":{"type":"string"},"found":{"type":"string"},"sourced":{"type":"boolean"}},"additionalProperties":false}"#,
        "the source file a test file is named after",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "path",
        r#"{"type":"string"}"#,
        "the path of the module",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "name",
        r#"{"type":"string"}"#,
        "the name of the module",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "language",
        r#"{"type":"string"}"#,
        "the language of the module",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "test_of",
        r#"{"type":"string"}"#,
        "the module this one tests, empty otherwise",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "files",
        r#"{"type":"integer"}"#,
        "the number of files",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "lines",
        r#"{"type":"integer"}"#,
        "the number of lines",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "dependents",
        r#"{"type":"integer"}"#,
        "the number of modules that depend on it",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "declares",
        r#"{"type":"integer"}"#,
        "the number of declarations",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "children",
        r#"{"type":"integer"}"#,
        "the number of child modules",
        DEFINED,
    ),
    row(
        AttributeSubject::Module,
        "symbols",
        r##"{"type":"array","items":{"$ref":"#/$defs/symbol"}}"##,
        "the symbols of the module",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "types",
        r#"{"type":"array","items":{"type":"object","properties":{"id":{"type":"string"},"name":{"type":"string"},"file":{"type":"string"},"line":{"type":"integer"},"methods":{"type":"integer"},"public_methods":{"type":"integer"},"lcom4":{"type":"integer"},"groups":{"type":"array","items":{"type":"array","items":{"type":"string"}}}},"additionalProperties":false}}"#,
        "the types of the module",
        "Hitz and Montazeri 1995, Measuring coupling and cohesion in object-oriented systems (LCOM4)",
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "parent",
        r##"{"type":["object","null"],"properties":{"path":{"type":"string"},"sole_user":{"type":"boolean"},"reaches":{"type":"array","items":{"$ref":"#/$defs/symbol"}},"called":{"type":"boolean"}},"additionalProperties":false}"##,
        "how the parent module uses it",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Module,
        "imports",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the distinct import paths the files of the module write, ascending",
        "Go `go list -json` (Imports); Rust `use` paths as the provider resolves them",
    ),
    row(
        AttributeSubject::Module,
        "tests",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the modules holding tests whose tested module (its test_of, else itself) is this module or holds it, ascending",
        "Go `go list -json` (TestGoFiles, XTestGoFiles); Rust `#[cfg(test)]` modules",
    ),
    row(
        AttributeSubject::Reference,
        "kind",
        r#"{"type":"string"}"#,
        "the kind of the reference: `call`, `read`, `write`, `type` or `import`",
        DEFINED,
    ),
    row(
        AttributeSubject::Reference,
        "resolution",
        r#"{"type":"string"}"#,
        "how the target was resolved",
        DEFINED,
    ),
    row(
        AttributeSubject::Reference,
        "from",
        r##"{"oneOf":[{"$ref":"#/$defs/symbol"},{"type":"object","properties":{"kind":{"const":"module"},"id":{"type":"string"},"module":{"type":"string"},"name":{"type":"string"},"qualified_name":{"type":"string"},"external":{"type":"boolean"}}}]}"##,
        "the declaration that holds the place, a symbol with the fields the check reads of one; at the top level of a file the module, `{kind: module, id, module, name, qualified_name, external}`, never null",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Reference,
        "to",
        r#"{"type":["object","null"]}"#,
        "the node the reference names, `{kind, id, module, name, qualified_name, external}`: `kind` is `symbol` or `module` for a declaration of the project, empty when nothing in the project resolves it, with `module` what leads its `::` path and `name` what ends it, and `external` as the provider stated",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Reference,
        "id",
        r#"{"type":"string"}"#,
        "`<from>#<kind>#<qualified_name>#<n>`, `n` counting equal ones in the holder; a module holds by the path of its file",
        DEFINED,
    ),
    row(
        AttributeSubject::Reference,
        "arguments",
        r#"{"type":"array","items":{"type":"object","properties":{"constant":{"type":"boolean"},"function":{"type":"boolean"}},"additionalProperties":false}}"#,
        "the arguments of a call, in order: whether each is a compile-time constant or a literal (Go states named constants too), and whether it is a function literal; those of the calls that call it join a curried call (`f(a)(b)`); empty for any other kind",
        DEFINED,
    )
    .gated(Capability::Calls),
    row(
        AttributeSubject::Reference,
        "enclosing",
        r#"{"type":"array","items":{"type":"object"}}"#,
        "the calls whose function-literal argument contains the place, innermost first, each as a call of `calls`; one for each place a call is written",
        DEFINED,
    )
    .gated(Capability::Calls),
    row(
        AttributeSubject::Reference,
        "file",
        r#"{"type":"string"}"#,
        "the path of the file the reference stands in",
        DEFINED,
    ),
    row(
        AttributeSubject::Reference,
        "line",
        r#"{"type":"integer"}"#,
        "the line of the identifier that names the target",
        DEFINED,
    ),
    row(
        AttributeSubject::Reference,
        "col",
        r#"{"type":"integer"}"#,
        "the column of the identifier that names the target",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "file",
        r#"{"type":"string"}"#,
        "the path of the file",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "text",
        r#"{"type":"string"}"#,
        "the text",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "line",
        r#"{"type":"integer"}"#,
        "the first line",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "end_line",
        r#"{"type":"integer"}"#,
        "the last line",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "col",
        r#"{"type":"integer"}"#,
        "the first column",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "standalone",
        r#"{"type":"boolean"}"#,
        "whether nothing precedes it on its line",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "before",
        r#"{"type":"string"}"#,
        "the text before it on its line",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "generated",
        r#"{"type":"boolean"}"#,
        "whether the file is generated",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "attached",
        r#"{"type":"boolean"}"#,
        "whether it is attached to a declaration",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "directive",
        r#"{"type":"boolean"}"#,
        "whether it is a suppression directive",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "banner",
        r#"{"type":"boolean"}"#,
        "whether it is a banner",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "top",
        r#"{"type":"boolean"}"#,
        "whether it starts on the first line",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "gap",
        r#"{"type":"integer"}"#,
        "the lines to the previous comment",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "blank",
        r#"{"type":"object","properties":{"file":{"type":"string"},"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the span of the blank lines before it",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Comment,
        "next",
        r#"{"type":"string"}"#,
        "the id of the declaration after it",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "next_name",
        r#"{"type":"string"}"#,
        "the name of the declaration after it",
        DEFINED,
    ),
    row(
        AttributeSubject::Comment,
        "span",
        r#"{"type":"object","properties":{"file":{"type":"string"},"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the file and the start and end",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Event,
        "kind",
        r#"{"type":"string"}"#,
        "the kind of event",
        DEFINED,
    ),
    row(
        AttributeSubject::Event,
        "detail",
        r#"{"type":"string"}"#,
        "what the event says",
        DEFINED,
    ),
    row(
        AttributeSubject::Event,
        "line",
        r#"{"type":"integer"}"#,
        "the first line",
        DEFINED,
    ),
    row(
        AttributeSubject::Event,
        "end_line",
        r#"{"type":"integer"}"#,
        "the last line",
        DEFINED,
    ),
    row(
        AttributeSubject::Event,
        "col",
        r#"{"type":"integer"}"#,
        "the first column",
        DEFINED,
    ),
    row(
        AttributeSubject::Event,
        "end_col",
        r#"{"type":"integer"}"#,
        "the last column",
        DEFINED,
    ),
    row(
        AttributeSubject::Event,
        "func",
        r#"{"type":"string"}"#,
        "the function it happens in",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "name",
        r#"{"type":"string"}"#,
        "the id of the rule",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "kind",
        r#"{"type":"string"}"#,
        "the kind of document",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "pack",
        r#"{"type":"string"}"#,
        "the pack the name puts it in",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "labels",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "the labels of the document",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "uid",
        r#"{"type":"string"}"#,
        "the stable id of the document",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "file",
        r#"{"type":"string"}"#,
        "the file the document is written in",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "line",
        r#"{"type":"integer"}"#,
        "the line it starts at",
        DEFINED,
    ),
    row(
        AttributeSubject::Rule,
        "conflicts",
        r#"{"type":"array","items":{"type":"object","properties":{"with":{"type":"array","items":{"type":"string"}},"kind":{"type":"string"},"basis":{"type":"string"},"witness":{"type":"object"},"resolved":{"type":"boolean"},"names":{"type":"array","items":{"type":"string"}},"uids":{"type":"array","items":{"type":"string"}}},"additionalProperties":false}}"#,
        "what the rule is proven to contradict",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Rule,
        "candidates",
        r#"{"type":"array","items":{"type":"object","properties":{"with":{"type":"array","items":{"type":"string"}},"kind":{"type":"string"},"basis":{"type":"string"},"witness":{"type":"object"},"resolved":{"type":"boolean"}},"additionalProperties":false}}"#,
        "the conflicts its examples declare",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "rule",
        r##"{"$ref":"#/$defs/rule"}"##,
        "the rule of the catalog the claim names; absent when the catalog has no such rule",
        UNKNOWN_RULE,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "rule_id",
        r#"{"type":"string"}"#,
        "the id of the rule the claim names, as written",
        RULE_ID,
    ),
    row(
        AttributeSubject::Directive,
        "rule_ids",
        r#"{"type":"array","items":{"type":"string"}}"#,
        "every id the directive names, as written",
        RULE_ID,
    ),
    row(
        AttributeSubject::Directive,
        "reason",
        r#"{"type":"string"}"#,
        "the reason given",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "marker",
        r#"{"type":"string"}"#,
        "the marker word, such as `lighthouse:disable-line`",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "form",
        r#"{"type":"string"}"#,
        "the form of the directive",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "used",
        r#"{"type":"boolean"}"#,
        "whether a finding was suppressed by it",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "settled",
        r#"{"type":"boolean"}"#,
        "whether the engine has judged it",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "range",
        r#"{"type":"boolean"}"#,
        "whether it opens a range",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "closes",
        r#"{"type":"boolean"}"#,
        "whether it closes a range",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "line",
        r#"{"type":"integer"}"#,
        "the line it is on",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "snippet",
        r#"{"type":"string"}"#,
        "what identifies it between runs",
        DEFINED,
    ),
    row(
        AttributeSubject::Directive,
        "place",
        r#"{"type":"object","properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "where a finding about it is reported",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "extent",
        r#"{"type":"object","properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the whole directive",
        DEFINED,
    )
    .revised(2),
    row(
        AttributeSubject::Directive,
        "rule_extent",
        r#"{"type":"object","properties":{"start":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false},"end":{"type":"object","properties":{"line":{"type":"integer"},"col":{"type":"integer"}},"additionalProperties":false}},"additionalProperties":false}"#,
        "the span a fix removes for one rule",
        DEFINED,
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
    /// What the provider must be able to do for the value to exist.
    capability: Option<Capability>,
}

impl HostNative {
    /// The row, for providers that declare `capability`.
    const fn gated(mut self, capability: Capability) -> Self {
        self.capability = Some(capability);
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
) -> HostNative {
    HostNative {
        subject,
        field,
        description,
        schema,
        version: 1,
        citation,
        capability: None,
    }
}
