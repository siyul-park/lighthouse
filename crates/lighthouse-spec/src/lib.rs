//! The spec kinds (rules, packs, project configuration), the `Catalog`
//! that merges them, and the CEL environment their expressions run in. It
//! knows no plugins and no libraries.

mod attribute;
mod attribute_use;
mod block;
mod catalog;
mod check;
mod command;
mod edit;
mod env;
mod error;
mod example;
mod expression;
mod files;
mod fix;
mod generated;
mod gitattributes;
mod ignores;
mod kinds;
mod model_check;
mod name;
pub use name::{SNAKE_CASE, problem as name_problem};
mod native;
mod options;
mod origin;
mod pack;
mod program;
mod project;
mod rule;
mod schema;
mod scope;
mod sources;
mod union;
mod validate;
mod walk;

use lighthouse_model::Schema;

pub use attribute::{
    Attribute, AttributeLanguage, AttributeParams, AttributeSpec, AttributeSubject, AttributeValue,
    CelValue, RESERVED_FIELDS,
};
pub use attribute_use::{AttributeRef, AttributeUse};
pub use block::{Block, CheckBlock, FixBlock, Server};
pub use catalog::load::{Files, load_local, local_dir, local_files};
pub use catalog::{Catalog, LOCAL_PACK};
pub use check::{At, CelCheck, Check, CheckKind, Identity, Select, Variable};
pub use command::CommandCheck;
pub use edit::KIND as EDIT_KIND;
pub use env::{Env, base};
pub use error::Error;
pub use example::{Example, ExampleFile, ExampleKind, Expect};
pub use expression::{
    Anchor, Call, FieldRead, OBJECT, PARAMS, REQUEST, REQUEST_FIELDS, ROOTS, RootReads,
    TemplatePart, VARIABLES, children, field_reads, free_variables, identifiers, is_empty_list,
    parse_template, program_calls, program_identifiers, root_reads, variable_reads,
};
pub use files::{Listing, ProjectFiles};
pub use fix::{CelFix, CommandFix, Fix, FixKind, FixScope, ModelFix, RpcFix};
pub use generated::markers as generated_markers;
pub use gitattributes::GitAttributes;
pub use ignores::matcher as ignore_matcher;
pub use kinds::{
    CONFIG, CONTENT, Content, ENTRIES, FILES, Hash, Held, OVERLAY, ROOT, Readable, STAT, Stamped,
    TREE, VIRTUAL, key, text,
};
pub use model_check::ModelCheck;
pub use native::{Definition, Languages, Native, NativeKind, NativeSpec, Observer};
pub use options::{LIMIT_ROLES, OptionSchema, OptionType, OptionsSchema, Shape, limit};
pub use origin::{Mark, Origin, Origins, ReadPath, is_root, is_subject, rooted_in};
pub use pack::{Pack, Section};
pub(crate) use pack::{PackSpec, SectionSpec};
pub use program::{
    Batching, Cwd, DEFAULT_TIMEOUT, LONG_TIMEOUT, Output, Point, Program, ProgramSpec, Sandbox,
    Sarif, SarifColumns, Stdin, Stream, file_attribute, request,
};
pub use project::{
    BUNDLED, CommandProtocol, Config, DocSpec, Entry, EnvironmentRule, EnvironmentSpec, Evaluation,
    EventsSpec, FILE_NAME, FILE_NAMES, FixEnvironment, FixPolicy, FixSpec, GlobSet, InjectionSpec,
    Layer, Layers, Level, ModelProvider, Models, OverrideSpec, PluginRef, ProjectSpec, Projects,
    RESERVED_PROVIDERS, Routing, RuleConfig, RuleSetting, Rules, SandboxSpec, SignalsSpec, Stage,
    Step, Surface, TestNamingSpec, Trace, glob_set, is_relative,
};
pub use rule::RuleStatus;
pub use rule::{LanguageSpec, Provenance, Rule, RuleSpec, authored_severity};
pub use scope::{Scope, Subject};
pub(crate) use sources::SourceMapSpec;
pub use sources::anchor;
pub use walk::{Entries, Kind, RACY_NS, Raw, Stat, Walked, read_entries};

/// The JSON Schema of every kind this crate defines.
pub fn descriptors() -> Vec<Schema> {
    let mut rule = Schema::new::<RuleSpec>();
    // The named shape a `$ref` of an option may point to.
    if let Some(defs) = rule
        .schema
        .get_mut("$defs")
        .and_then(serde_json::Value::as_object_mut)
    {
        defs.insert(
            "limit".to_owned(),
            serde_json::to_value(limit()).expect("a shape serializes"),
        );
    }
    vec![
        rule,
        Schema::new::<AttributeSpec>(),
        Schema::bare::<EnvironmentSpec>(),
        Schema::new::<PackSpec>(),
        Schema::new::<ProjectSpec>(),
        Schema::new::<SourceMapSpec>(),
    ]
}
