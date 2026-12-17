//! The engine that renders the generated docs from their templates. A template
//! reads one [`Context`] and nothing else: it has no files, environment, clock
//! or network. The fuel bounds the work of a template; a list nested into
//! itself many times can still print as a very large text.

use std::{fmt, sync::LazyLock, thread};

use lighthouse_model::squash;
use minijinja::{
    AutoEscape, Environment, Error, ErrorKind, UndefinedBehavior, Value, context,
    syntax::SyntaxConfig, value::Serde,
};

use super::{AGENT_LOOP, Context, NOTICE, ParamDoc, RuleDoc, SKILL_MARKER};

/// How much a template may do before the engine stops it. The largest bundled
/// page uses about a fiftieth of it.
const FUEL: u64 = 1_000_000;

/// The largest template a project may write, in bytes: the parser of the
/// engine recurses, so a template of unbounded size can overflow the stack.
pub const MAX_TEMPLATE_BYTES: usize = 64 * 1024;

/// The stack a project template renders on: room for the deepest expression
/// of a template of [`MAX_TEMPLATE_BYTES`].
const RENDER_STACK_BYTES: usize = 128 * 1024 * 1024;

/// The templates of Lighthouse's own output, by the name they are included
/// under. A project's template cannot reach them.
const TEMPLATES: [(&str, &str); 3] = [
    ("rule", include_str!("templates/rule.md.j2")),
    ("params", include_str!("templates/params.md.j2")),
    ("skill", include_str!("templates/skill.md.j2")),
];

/// The bundled templates, with the globals of Lighthouse's own output.
static ENGINE: LazyLock<Environment<'static>> = LazyLock::new(|| {
    let mut env = environment();
    env.add_global("agent_loop", AGENT_LOOP.trim_end());
    env.add_global("notice", NOTICE);
    env.add_global("skill_marker", SKILL_MARKER);
    for (name, text) in TEMPLATES {
        env.add_template(name, text)
            .expect("a bundled template parses");
    }
    env
});

/// The templates of a project: the same language, and no template of
/// Lighthouse's to extend or include.
static PROJECT: LazyLock<Environment<'static>> = LazyLock::new(environment);

/// Why a template of a project could not be rendered, with where.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateError {
    name: String,
    line: Option<usize>,
    column: Option<usize>,
    kind: String,
    detail: Option<String>,
}

impl TemplateError {
    fn failed(name: &str, why: &dyn fmt::Display) -> Self {
        Self {
            name: name.to_owned(),
            line: None,
            column: None,
            kind: why.to_string(),
            detail: None,
        }
    }

    fn too_large(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            line: None,
            column: None,
            kind: "the template is larger than 64 KiB".to_owned(),
            detail: None,
        }
    }

    fn new(name: &str, error: &Error) -> Self {
        let column = match (error.template_source(), error.range()) {
            (Some(source), Some(range)) => {
                let start = range.start.min(source.len());
                let line_start = source[..start].rfind('\n').map_or(0, |at| at + 1);
                Some(source[line_start..start].chars().count() + 1)
            }
            _ => None,
        };
        Self {
            name: name.to_owned(),
            line: error.line(),
            column: error.line().and(column),
            kind: error.kind().to_string(),
            detail: error.detail().map(str::to_owned),
        }
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.name)?;
        if let Some(line) = self.line {
            write!(f, ":{line}")?;
            if let Some(column) = self.column {
                write!(f, ":{column}")?;
            }
        }
        write!(f, ": {}", self.kind)?;
        if let Some(detail) = &self.detail {
            write!(f, ": {detail}")?;
        }
        Ok(())
    }
}

impl std::error::Error for TemplateError {}

/// The agent skill of the context: the loop, and a digest of the rules the
/// project checks. It ends in one newline.
///
/// # Panics
///
/// When the bundled template fails: that is a bug in the template, which its
/// tests catch.
pub fn render_skill(context: &Context) -> String {
    let rendered = ENGINE
        .get_template("skill")
        .and_then(|t| t.render(Value::from(Serde(context))))
        .unwrap_or_else(|e| panic!("the skill template failed: {e:#}"));
    format!("{}\n", rendered.trim_end())
}

/// The table of params, or nothing for none; it ends in a blank line.
///
/// # Panics
///
/// As [`render_skill`].
pub fn render_params(params: &[ParamDoc]) -> String {
    ENGINE
        .get_template("params")
        .and_then(|t| t.render(context!(params => Serde(params))))
        .unwrap_or_else(|e| panic!("the params template failed: {e:#}"))
}

/// The entry of one rule, titled at heading 1, with a trailing newline.
///
/// # Panics
///
/// As [`render_skill`].
pub fn render_rule(rule: &RuleDoc) -> String {
    ENGINE
        .get_template("rule")
        .and_then(|t| t.render(context!(rule => Serde(rule))))
        .unwrap_or_else(|e| panic!("the rule template failed: {e:#}"))
}

/// The document a project's template renders from `context`, ending in one
/// newline. `name` is the path that errors show.
pub fn render_source(name: &str, text: &str, context: &Context) -> Result<String, TemplateError> {
    if text.len() > MAX_TEMPLATE_BYTES {
        return Err(TemplateError::too_large(name));
    }
    // The parser and the evaluator recurse with the depth of an expression, so
    // a template of the largest size runs on a stack of its own, whatever
    // the stack of the caller is.
    let rendered = thread::scope(|scope| {
        thread::Builder::new()
            .stack_size(RENDER_STACK_BYTES)
            .spawn_scoped(scope, || {
                PROJECT.render_named_str(name, text, Value::from(Serde(context)))
            })
            .map_err(|e| TemplateError::failed(name, &e))?
            .join()
            .map_err(|_| TemplateError::failed(name, &"the renderer panicked"))?
            .map_err(|e| TemplateError::new(name, &e))
    })?;
    Ok(format!("{}\n", rendered.trim_end()))
}

/// `text` on one line, safe inside a table cell.
pub(super) fn cell(text: &str) -> String {
    pipes(&squash(text))
}

/// The syntax, filters and limits every template runs under.
fn environment() -> Environment<'static> {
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
    env.add_filter("code", |text: &str| code(text));
    env.add_filter("json", |value: Value| {
        serde_json::to_string(&value)
            .map_err(|e| Error::new(ErrorKind::InvalidOperation, e.to_string()))
    });
    env
}

/// `text` with each `|` escaped, so that it keeps its cell in a table row.
fn pipes(text: &str) -> String {
    text.replace('|', "\\|")
}

/// `text` as one Markdown code span that stays in its cell and reads back as
/// the text: nothing for empty text, which has no code span; each line ending
/// a space; a delimiter one backtick longer than the longest run; and a space
/// of padding where a renderer would strip one, at a backtick or at a space
/// on both ends of text that is not all spaces.
fn code(text: &str) -> String {
    let text = text.replace("\r\n", " ").replace(['\n', '\r'], " ");
    if text.is_empty() {
        return text;
    }
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest + 1);
    let spaced = text.starts_with(' ') && text.ends_with(' ') && !text.trim_matches(' ').is_empty();
    let pad = if text.starts_with('`') || text.ends_with('`') || spaced {
        " "
    } else {
        ""
    };
    format!("{fence}{pad}{}{pad}{fence}", pipes(&text))
}
