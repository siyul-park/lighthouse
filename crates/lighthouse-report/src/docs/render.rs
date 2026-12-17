//! The engine that renders the generated docs from their templates. A template
//! reads one [`Context`] and nothing else: it has no files, environment, clock
//! or network, and the fuel bounds its time and memory.

use std::sync::LazyLock;

use lighthouse_model::squash;
use minijinja::{
    AutoEscape, Environment, Error, ErrorKind, UndefinedBehavior, Value, context,
    syntax::SyntaxConfig, value::Serde,
};

use super::{AGENT_LOOP, Context, NOTICE, RuleDoc, SKILL_MARKER};

/// How much a template may do before the engine stops it. The largest bundled
/// page uses about a fiftieth of it.
const FUEL: u64 = 1_000_000;

/// The templates that render the generated docs. The name is the one a
/// project's template extends or includes.
const TEMPLATES: [(&str, &str); 4] = [
    ("rule", include_str!("templates/rule.md.j2")),
    ("params", include_str!("templates/params.md.j2")),
    ("pack", include_str!("templates/pack.md.j2")),
    ("skill", include_str!("templates/skill.md.j2")),
];

static ENGINE: LazyLock<Environment<'static>> = LazyLock::new(|| {
    let mut env = Environment::new();
    env.set_syntax(
        SyntaxConfig::builder()
            .trim_blocks(true)
            .lstrip_blocks(true)
            .keep_trailing_newline(true)
            .build()
            .expect("the syntax of the templates is valid"),
    );
    env.set_auto_escape_callback(|_| AutoEscape::None);
    env.set_undefined_behavior(UndefinedBehavior::Strict);
    env.set_debug(true);
    env.set_fuel(Some(FUEL));
    env.add_filter("squash", |text: &str| squash(text));
    env.add_filter("cell", |text: &str| cell(text));
    env.add_filter("json", |value: Value| {
        serde_json::to_string(&value)
            .map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))
    });
    env.add_global("agent_loop", AGENT_LOOP.trim_end());
    env.add_global("notice", NOTICE);
    env.add_global("skill_marker", SKILL_MARKER);
    for (name, text) in TEMPLATES {
        env.add_template(name, text)
            .expect("a bundled template parses");
    }
    env
});

/// A template of the bundled set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltIn {
    /// The page of the first pack of the context.
    Pack,
    /// The agent skill: the loop, and a digest of the rules the project checks.
    Skill,
}

impl BuiltIn {
    fn name(self) -> &'static str {
        match self {
            Self::Pack => "pack",
            Self::Skill => "skill",
        }
    }
}

/// `text` on one line, safe inside a table cell.
pub(super) fn cell(text: &str) -> String {
    squash(text).replace('|', "\\|")
}

/// The document `template` renders from `context`, ending in one newline.
///
/// # Panics
///
/// When a bundled template fails: that is a bug in the template, which its
/// tests catch.
pub fn render_builtin(template: BuiltIn, context: &Context) -> String {
    let rendered = ENGINE
        .get_template(template.name())
        .and_then(|t| t.render(Value::from(Serde(context))))
        .unwrap_or_else(|e| panic!("the {} template failed: {e:#}", template.name()));
    format!("{}\n", rendered.trim_end())
}

/// The entry of one rule, titled at heading 1, with a trailing newline.
///
/// # Panics
///
/// As [`render_builtin`].
pub fn render_rule(rule: &RuleDoc) -> String {
    ENGINE
        .get_template("rule")
        .and_then(|t| t.render(context!(rule => Serde(rule), depth => 1)))
        .unwrap_or_else(|e| panic!("the rule template failed: {e:#}"))
}
