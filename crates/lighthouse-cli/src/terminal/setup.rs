//! `lighthouse init --agent claude-code`: registers the MCP server, the
//! hooks, the attribution of the agent's judgments and the skill in the
//! project. Existing content is merged, never overwritten, and a second run
//! changes nothing.

use std::path::Path;

use lighthouse_model::{read_optional, write_atomic};
use lighthouse_session::SKILL_MARKER;
use serde_json::{Value, json};

use crate::terminal::{
    Result, docs,
    hook::{COMMAND, EDIT_TOOLS, Event},
};
use lighthouse_cli::surface::reply::ATTRIBUTED_TO;

const MCP_FILE: &str = ".mcp.json";
const SETTINGS_FILE: &str = ".claude/settings.json";
const SKILL_FILE: &str = ".claude/skills/lighthouse/SKILL.md";
/// The variable `--attributed-to` reads, and what it says for Claude Code.
const AGENT: &str = "agent:claude-code";
/// Seconds a hook may run: it analyzes the whole project, so allow a large
/// one time; the Stop hook checks every file the session edited.
const EDIT_TIMEOUT: u64 = 120;
const STOP_TIMEOUT: u64 = 300;
/// The prompt and session hooks run no check. They read the catalog and the
/// local store, and a session start the languages of the changed files, which
/// starts a language plugin once, until its answer is kept.
const SIGNAL_TIMEOUT: u64 = 10;

/// Sets up Claude Code in the project at `root`, printing what changed.
pub(crate) fn claude_code(config: Option<&Path>, root: &Path) -> Result<()> {
    mcp(&root.join(MCP_FILE))?;
    hooks(&root.join(SETTINGS_FILE))?;
    attribution(&root.join(SETTINGS_FILE))?;
    skill(config, root)
}

fn mcp(path: &Path) -> Result<()> {
    let mut doc = read_json(path)?;
    let servers = object(&mut doc, "mcpServers", path)?;
    match servers.get("lighthouse") {
        Some(existing) if existing == &entry() => println!("{}: unchanged", path.display()),
        Some(_) => println!(
            "{}: kept your `lighthouse` server entry (it differs from `lighthouse mcp`)",
            path.display()
        ),
        None => {
            servers.insert("lighthouse".to_owned(), entry());
            write_json(path, &doc)?;
            println!("{}: added the `lighthouse` MCP server", path.display());
        }
    }
    Ok(())
}

fn entry() -> Value {
    json!({ "command": "lighthouse", "args": ["mcp"] })
}

fn hooks(path: &Path) -> Result<()> {
    let mut doc = read_json(path)?;
    let hooks = object(&mut doc, "hooks", path)?;
    let mut added = Vec::new();
    let edits = EDIT_TOOLS.join("|");
    for (event, matcher, timeout) in [
        (Event::PreToolUse, Some(&edits), EDIT_TIMEOUT),
        (Event::PostToolUse, Some(&edits), EDIT_TIMEOUT),
        (Event::Stop, None, STOP_TIMEOUT),
        (Event::UserPromptSubmit, None, SIGNAL_TIMEOUT),
        (Event::SessionStart, None, SIGNAL_TIMEOUT),
    ] {
        let name = event.name();
        let groups = hooks
            .entry(name.to_owned())
            .or_insert_with(|| json!([]))
            .as_array_mut()
            .ok_or_else(|| format!("{}: `hooks.{name}` is not a list", path.display()))?;
        if groups.iter().any(ours) {
            continue;
        }
        let mut group = json!({
            "hooks": [{ "type": "command", "command": event.command(), "timeout": timeout }]
        });
        if let Some(matcher) = matcher {
            group["matcher"] = json!(matcher);
        }
        groups.push(group);
        added.push(name);
    }
    if added.is_empty() {
        println!("{}: unchanged", path.display());
        return Ok(());
    }
    write_json(path, &doc)?;
    println!("{}: added {} hook(s)", path.display(), added.join(" and "));
    Ok(())
}

/// Who the agent's own `lighthouse` commands are attributed to: Claude Code
/// sets `env` of its settings for the commands it runs, so that a judgment
/// made through Bash is the agent's and not the person's at the keyboard.
fn attribution(path: &Path) -> Result<()> {
    let mut doc = read_json(path)?;
    let env = object(&mut doc, "env", path)?;
    match env.get(ATTRIBUTED_TO) {
        Some(existing) if existing == AGENT => println!("{}: unchanged", path.display()),
        Some(_) => println!(
            "{}: kept your `{ATTRIBUTED_TO}` (it is not `{AGENT}`)",
            path.display()
        ),
        None => {
            env.insert(ATTRIBUTED_TO.to_owned(), json!(AGENT));
            write_json(path, &doc)?;
            println!(
                "{}: attributed the agent's judgments to `{AGENT}`",
                path.display()
            );
        }
    }
    Ok(())
}

/// Whether a matcher group already runs a Lighthouse hook.
fn ours(group: &Value) -> bool {
    group["hooks"].as_array().is_some_and(|hooks| {
        hooks.iter().any(|h| {
            h["command"]
                .as_str()
                .is_some_and(|c| c.trim_start().starts_with(COMMAND))
        })
    })
}

fn skill(config: Option<&Path>, root: &Path) -> Result<()> {
    let path = root.join(SKILL_FILE);
    let text = docs::skill_text(root, config)?;
    match read_optional(&path)? {
        Some(current) if current == text => println!("{}: unchanged", path.display()),
        Some(current) if !current.contains(SKILL_MARKER) => println!(
            "{}: kept your skill file (it is not generated)",
            path.display()
        ),
        Some(_) => {
            write_atomic(&path, &text)?;
            println!("{}: refreshed", path.display());
        }
        None => {
            write_atomic(&path, &text)?;
            println!("{}: wrote the Lighthouse skill", path.display());
        }
    }
    Ok(())
}

/// The JSON object in `path`, an empty one when the file does not exist.
fn read_json(path: &Path) -> Result<Value> {
    match read_optional(path)? {
        Some(text) if !text.trim().is_empty() => serde_json::from_str(&text).map_err(|e| {
            format!(
                "{} is not valid JSON ({e}); fix it or merge by hand",
                path.display()
            )
            .into()
        }),
        _ => Ok(json!({})),
    }
}

fn write_json(path: &Path, doc: &Value) -> Result<()> {
    write_atomic(path, &format!("{}\n", serde_json::to_string_pretty(doc)?))?;
    Ok(())
}

/// The object under `key` of the document, created when missing.
fn object<'a>(
    doc: &'a mut Value,
    key: &str,
    path: &Path,
) -> Result<&'a mut serde_json::Map<String, Value>> {
    let root = doc
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", path.display()))?;
    root.entry(key.to_owned())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{}: `{key}` is not an object", path.display()).into())
}
