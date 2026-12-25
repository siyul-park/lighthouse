//! The descriptor of a rule: how its check and its fix run, whatever the
//! provider, in one shape. Every report that tells a person or an agent what
//! to do with a finding shows it: the rule list, a group of findings, the
//! brief of a finding. The session builds it from the rule, the project
//! and what this machine can run; this module is its shape and the words it
//! is told in.

use lighthouse_model::{Safety, Unavailable};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::{Value, json};

/// What an application of a fix is aimed at.
#[derive(Debug, Clone, Copy)]
pub enum Aim<'a> {
    /// Every finding of a rule.
    Rule(&'a str),
    /// Findings, by their fingerprints or prefixes of at least 7 characters.
    Findings(&'a [&'a str]),
}

impl Apply {
    /// The application of the fixes `aim` names; `unsafe_fixes` asks for
    /// permission to write the `unsafe` ones, as applying their previews
    /// does. Without it the `unsafe` ones are previewed, not written.
    pub fn of(aim: Aim<'_>, unsafe_fixes: bool) -> Self {
        let (selector, mut arguments) = match aim {
            Aim::Rule(id) => (format!("--rule {id}"), json!({ "rule": [id] })),
            Aim::Findings(fingerprints) => (
                fingerprints
                    .iter()
                    .map(|fingerprint| format!("--fingerprint {fingerprint}"))
                    .collect::<Vec<_>>()
                    .join(" "),
                json!({ "fingerprints": fingerprints }),
            ),
        };
        let permission = if unsafe_fixes {
            arguments["unsafeFixes"] = json!(true);
            " --unsafe-fixes"
        } else {
            ""
        };
        Self {
            apply: format!("lighthouse check --fix{permission} {selector}"),
            tool: ToolCall {
                name: "fix",
                arguments,
            },
        }
    }

    /// The tool call as a line: its name and arguments.
    pub fn tool_line(&self) -> String {
        format!("{} {}", self.tool.name, self.tool.arguments)
    }
}

/// The check and the fix of a rule, and whether a finding of it has a
/// brief to fix it by hand.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Descriptor {
    pub check: CheckInfo,
    /// Absent when the rule has no fix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fix: Option<FixInfo>,
    /// `review_show` gives a brief for a finding whose fix is absent, `unsafe`
    /// or not running: the way to fix it by hand.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub brief: bool,
}

impl Descriptor {
    /// The line an agent reads under a rule: what its fix is and how to
    /// apply it, else how to get the brief of the finding `fingerprint` names;
    /// none when no store holds one. `tool_form` names tool calls, not command
    /// lines.
    pub fn line(&self, fingerprint: Option<&str>, tool_form: bool) -> String {
        let brief = fingerprint.map(|fingerprint| {
            if tool_form {
                format!("review_show {fingerprint} for a brief")
            } else {
                format!("lighthouse review show {fingerprint} for a brief")
            }
        });
        let then = |said: String, next: Option<String>| match next {
            Some(next) => format!("{said} \u{2014} {next}"),
            None => said,
        };
        let Some(fix) = &self.fix else {
            return then("fix: none".to_owned(), brief);
        };
        let how = match (fix.why, fix.written) {
            (Some(why), _) => format!(", not running: {why}"),
            (None, Some(false)) => ", previewed; apply each preview by its fingerprint".to_owned(),
            (None, Some(true)) => ", written under `[spec.fix] unsafe`".to_owned(),
            (None, None) => String::new(),
        };
        let next = match fix.why {
            Some(_) => brief,
            None if tool_form => Some(fix.apply.tool_line()),
            None => Some(fix.apply.apply.clone()),
        };
        then(format!("fix: {} ({}{how})", fix.safety, fix.by), next)
    }
}

/// How the fix of a rule runs here.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct FixInfo {
    /// The `type` of the fix.
    #[schemars(extend("enum" = lighthouse_spec::BLOCK_TYPES))]
    pub by: &'static str,
    /// The effective safety of the fix at best: a provider can only lower it.
    pub safety: Safety,
    /// False when the fix cannot run, and `why` says why.
    pub runs: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<Unavailable>,
    /// Whether an `unsafe` fix run without `--unsafe-fixes` is written
    /// (`[spec.fix] unsafe`) or previewed. Absent for a `safe` fix.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub written: Option<bool>,
    #[serde(flatten)]
    pub apply: Apply,
}

/// How a fix is applied, said both ways: the command line and the tool call.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Apply {
    /// The command line.
    pub apply: String,
    pub(crate) tool: ToolCall,
}

/// A tool call: the twin of a command line.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub(crate) struct ToolCall {
    pub(crate) name: &'static str,
    pub(crate) arguments: Value,
}

/// How the check of a rule runs here.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct CheckInfo {
    /// The `type` of the check: what decides the findings of the rule.
    #[schemars(extend("enum" = lighthouse_spec::BLOCK_TYPES))]
    pub by: &'static str,
    /// False when the check cannot run in this project, such as a command
    /// when the sandbox is unavailable.
    pub runs: bool,
}
