use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

use lighthouse_model::{read_optional, write_atomic};
use lighthouse_session::{DOCS_DIR, Session, configured_docs, contained, pack_docs, skill_for};

use crate::terminal::{Result, reference};

/// Where the skill of Lighthouse's own reference lies.
const SKILL_DOC: &str = "skills/lighthouse/SKILL.md";

/// The documents of a project by path relative to its root, and the root.
struct Outputs {
    root: PathBuf,
    files: BTreeMap<PathBuf, String>,
}

pub fn generate(config: Option<&Path>, reference: bool) -> Result<u8> {
    let Some(outputs) = outputs(config, reference)? else {
        return Ok(0);
    };
    if reference {
        for orphan in orphans(&outputs)? {
            fs::remove_file(outputs.root.join(&orphan))?;
            println!("removed {}", orphan.display());
        }
    }
    for (path, text) in &outputs.files {
        write_atomic(&contained(&outputs.root, &slashed(path))?, text)?;
        println!("wrote {}", path.display());
    }
    Ok(0)
}

pub fn check(config: Option<&Path>, reference: bool) -> Result<u8> {
    let Some(outputs) = outputs(config, reference)? else {
        return Ok(0);
    };
    let mut problems = Vec::new();
    for (path, text) in &outputs.files {
        match read_optional(&contained(&outputs.root, &slashed(path))?)? {
            Some(current) if current == *text => {}
            Some(_) => problems.push(format!("{} is stale", path.display())),
            None => problems.push(format!("{} is missing", path.display())),
        }
    }
    if reference {
        for orphan in orphans(&outputs)? {
            problems.push(format!("{} is not generated", orphan.display()));
        }
    }
    for problem in &problems {
        eprintln!("lighthouse: {problem}");
    }
    if !problems.is_empty() {
        let flag = if reference { " --reference" } else { "" };
        eprintln!("lighthouse: run `lighthouse docs generate{flag}` to refresh");
    }
    Ok(u8::from(!problems.is_empty()))
}

/// The agent skill of this project: its catalog and configuration.
pub fn skill_text(config: Option<&Path>) -> Result<String> {
    skill_for(&Session::load_or_default(config)?)
}

/// Every document `generate` writes and `check` compares, rendered before
/// the first is written so that an error leaves the files as they are; `None`
/// after saying that nothing is configured.
fn outputs(config: Option<&Path>, reference: bool) -> Result<Option<Outputs>> {
    let session = Session::load_or_default(config)?;
    let mut files = configured_docs(&session)?;
    if reference {
        files.extend(reference_docs(&session)?);
    }
    if files.is_empty() {
        println!(
            "nothing to generate: configure `[[spec.docs]]` in lighthouse.toml, or pass `--reference` for Lighthouse's own reference"
        );
        return Ok(None);
    }
    Ok(Some(Outputs {
        root: session.root.clone(),
        files,
    }))
}

/// Lighthouse's own reference: the rule pages, the references of the commands
/// and of the tools, and the skill.
fn reference_docs(session: &Session) -> Result<BTreeMap<PathBuf, String>> {
    let mut docs: BTreeMap<PathBuf, String> = pack_docs(&session.root)?
        .into_iter()
        .map(|(path, text)| (Path::new("docs").join(path), text))
        .collect();
    docs.insert(Path::new("docs").join(reference::CLI_DOC), reference::cli());
    docs.insert(Path::new("docs").join(reference::MCP_DOC), reference::mcp());
    docs.insert(PathBuf::from(SKILL_DOC), skill_for(session)?);
    Ok(docs)
}

/// The files under the generated rule pages that nothing produces, relative
/// to the root.
fn orphans(outputs: &Outputs) -> Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    let mut pending = vec![PathBuf::from("docs").join(DOCS_DIR)];
    while let Some(dir) = pending.pop() {
        let entries = match fs::read_dir(outputs.root.join(&dir)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("cannot read {}: {e}", dir.display()).into()),
        };
        for entry in entries {
            let entry = entry?;
            let path = dir.join(entry.file_name());
            if entry.file_type()?.is_dir() {
                pending.push(path);
            } else if !outputs.files.contains_key(&path) {
                found.push(path);
            }
        }
    }
    found.sort();
    Ok(found)
}

/// `path` with `/` between its parts, as a project writes it.
fn slashed(path: &Path) -> String {
    path.iter()
        .map(|part| part.to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
