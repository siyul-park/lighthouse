//! The commands that set up and tend a project: `init`, `cache clean`.

use std::{env, fs, path::Path};

use lighthouse_model::{STATE_DIR, read_optional, write_atomic};
use lighthouse_session::{
    AUTHORING, DEFAULT_CONFIG, Extended, FILE_NAME, ensure_extends, local_dir,
};

use crate::terminal::{Result, command::Agent, setup};

pub(crate) fn cache_clean(config: Option<&Path>) -> Result<u8> {
    let root = lighthouse_session::project_root(config)?;
    let dir = lighthouse_session::cache::dir(&root);
    let had = lighthouse_session::cache::clean(&dir)?;
    println!(
        "{} {}",
        if had {
            "deleted"
        } else {
            "nothing to delete at"
        },
        dir.display()
    );
    Ok(0)
}

pub(crate) fn init(config: Option<&Path>, agent: Option<Agent>) -> Result<u8> {
    let dir = env::current_dir()?;
    let path = dir.join(FILE_NAME);
    if path.exists() {
        if agent.is_none() {
            return Err(format!("{} already exists", path.display()).into());
        }
        println!("kept {}", path.display());
    } else {
        fs::write(&path, DEFAULT_CONFIG)?;
        println!("wrote {}", path.display());
        // The judgment log is committed; branches that both appended merge by
        // keeping the lines of both.
        let attributes = format!("{STATE_DIR}/judgments.jsonl merge=union");
        if ensure_line(&path.with_file_name(".gitattributes"), &attributes)? {
            println!("added the judgment log to .gitattributes (merge=union)");
        }
    }
    // A project with rules of its own extends the project that says where
    // their CEL is.
    if local_dir(&dir).is_dir() {
        match ensure_extends(&dir, AUTHORING)? {
            Extended::Added(path) => println!("added {AUTHORING} to extends in {}", path.display()),
            Extended::Manual(path) => {
                println!("add {AUTHORING} to extends in {} by hand", path.display());
            }
            Extended::Present => {}
        }
    }
    // The store is a local cache of one machine's checks and reviews.
    // So is the repository-local configuration: one person's models and
    // approvals, not the project's.
    for ignore in [
        format!("{STATE_DIR}/*.db*"),
        lighthouse_session::environment::LOCAL_PATH.to_owned(),
    ] {
        if ensure_line(&path.with_file_name(".gitignore"), &ignore)? {
            println!("added {ignore} to .gitignore");
        }
    }
    if let Some(Agent::ClaudeCode) = agent {
        setup::claude_code(config, &dir)?;
    }
    Ok(0)
}

/// Adds `line` to the file, creating it if needed; false when the file
/// already has it.
fn ensure_line(path: &Path, line: &str) -> Result<bool> {
    let mut text = read_optional(path)?.unwrap_or_default();
    if text.lines().any(|existing| existing.trim() == line) {
        return Ok(false);
    }
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(line);
    text.push('\n');
    write_atomic(path, &text)?;
    Ok(true)
}
