//! Authoring project-local rules. A change is written to
//! `.lighthouse/rules` only after the candidate layer loads, its checks
//! compile and every example passes the whole engine or is listed for review; a rejected change leaves
//! the project exactly as it was.

use std::{
    collections::BTreeMap,
    fs,
    fs::File,
    path::{Path, PathBuf},
};

use lighthouse_model::{API_VERSION, Attribution, STATE_DIR, new_uid};
use lighthouse_report::Detail;
use lighthouse_spec::{Catalog, local_dir, local_files};
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;

use crate::{
    AUTHORING, Extended, Result, RuleTest, Session,
    consistency::{Refused, Target, compare_versions, examine, overlay},
    ensure_extends,
    signal::{DUPLICATE_THRESHOLD, Duplicate, candidates, record_proposal, settle_derived},
};

/// Most possible duplicates a reply names.
const DUPLICATES: usize = 3;

/// Held while a rule is authored. Its name matches the `.lighthouse/*.db*`
/// ignore that `init` writes, so it stays out of version control.
const LOCK_FILE: &str = "authoring.db-lock";

/// A rule change that passed its gate and was written: the
/// `RuleReport` kind.
#[derive(Debug, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Authored {
    pub id: String,
    pub path: PathBuf,
    pub created: bool,
    /// What the gate ran before the rule was written.
    #[serde(rename = "tested")]
    pub test: RuleTest,
    /// What to do next.
    pub note: String,
    /// Existing rules the new one may repeat; the rule is written
    /// anyway, because a person decides.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub duplicates: Vec<Duplicate>,
    /// The signals now recorded or linked, by id.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub signals: Vec<String>,
    /// Signals the document names that the store does not hold.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub unknown_signals: Vec<String>,
}

/// A project held for authoring, with the local rules it has now: another
/// writer may have changed them while this one waited.
struct Locked {
    files: BTreeMap<String, String>,
    session: Session,
    _lock: File,
}

/// Adds the local rule the `Rule` document describes. The document is
/// complete: `metadata.name` is its id (`local/<name>`), `spec` carries the
/// examples. A missing `apiVersion` or `metadata.uid` is filled in, and a
/// missing `spec.status` is `proposed`: only a person accepts a rule.
/// Rules that may repeat it are named in the result, and the signals it
/// derives from become recorded.
pub fn create_rule(session: &Session, mut document: Value, by: &Attribution) -> Result<Authored> {
    let (id, name) = local_name(&document)?;
    let Locked {
        files,
        session,
        _lock,
    } = locked(session)?;
    let session = &session;
    if files.contains_key(&file_name(&name)) {
        return Err(format!("`{id}` already exists; change it with `rule update`").into());
    }
    complete(&mut document);
    if let Some(spec) = document.get_mut("spec").and_then(Value::as_object_mut) {
        spec.entry("status")
            .or_insert_with(|| Value::String("proposed".to_owned()));
    }
    let query = format!(
        "{} {}",
        document
            .pointer("/spec/title")
            .and_then(Value::as_str)
            .unwrap_or_default(),
        document
            .pointer("/spec/requirement")
            .and_then(Value::as_str)
            .unwrap_or_default()
    );
    let duplicates = candidates(session, &query, Some(&id), DUPLICATE_THRESHOLD, DUPLICATES)?;
    let mut authored = commit(session, &id, &name, document, Some(duplicates), by)?;
    extend_authoring(session, &mut authored)?;
    Ok(authored)
}

/// Replaces the local rule the `Rule` document names with it, keeping
/// the uid the rule has. A bundled rule is not changed in place: its
/// level and params are the project's `rules`, and different wording or
/// examples are a local rule.
pub fn replace_rule(session: &Session, mut document: Value, by: &Attribution) -> Result<Authored> {
    let id = document_id(&document)?;
    let Locked {
        files,
        session,
        _lock,
    } = locked(session)?;
    let session = &session;
    let Some(name) = id.strip_prefix("local/") else {
        if session.catalog.rule(&id).is_none() {
            return Err(format!("unknown rule `{id}`").into());
        }
        return Err(format!(
            "`{id}` is not a local rule of this project: set its level and params in `rules` of lighthouse.toml, or write a local rule with `rule create`"
        )
        .into());
    };
    checked_name(name)?;
    let text = files
        .get(&file_name(name))
        .ok_or_else(|| format!("`{id}` is not a local rule of this project"))?;
    let uid = parse(text)?
        .pointer("/metadata/uid")
        .cloned()
        .filter(Value::is_string);
    complete(&mut document);
    if let (Some(uid), Some(metadata)) = (uid, document.get_mut("metadata")) {
        metadata["uid"] = uid;
    }
    let name = name.to_owned();
    commit(session, &id, &name, document, None, by)
}

/// The id of a document and the name of the file it is kept in.
pub(crate) fn local_name(document: &Value) -> Result<(String, String)> {
    let id = document_id(document)?;
    let name = id
        .strip_prefix("local/")
        .ok_or_else(|| format!("id is `{id}`, a local rule is `local/<name>`"))?
        .to_owned();
    checked_name(&name)?;
    Ok((id, name))
}

/// Fills in what a document may leave out: the API version and a uid.
pub(crate) fn complete(document: &mut Value) {
    if let Some(map) = document.as_object_mut() {
        map.entry("apiVersion")
            .or_insert_with(|| Value::String(API_VERSION.to_owned()));
    }
    ensure_uid(document);
}

/// The project's local layer with `doc` as the rule `name`, in memory:
/// nothing is written.
pub(crate) fn layer(session: &Session, name: &str, doc: &Value) -> Result<Catalog> {
    let mut files: BTreeMap<String, String> = local_files(&session.root)?.unwrap_or_default();
    files.insert(file_name(name), serde_norway::to_string(doc)?);
    Ok(Catalog::from_local(files, session.comp.cel())?)
}

/// A project with rules of its own extends `core/authoring`, which says
/// where the CEL of those files is; a rule just written adds it when the
/// project does not have it yet.
fn extend_authoring(session: &Session, authored: &mut Authored) -> Result<()> {
    if session
        .config
        .extends()
        .iter()
        .any(|name| name == AUTHORING)
    {
        return Ok(());
    }
    let said = match ensure_extends(&session.root, AUTHORING)? {
        Extended::Added(path) => format!(
            "added `{AUTHORING}` to `extends` in {} (it needs the plugins lang-yaml and lang-toml)",
            path.display()
        ),
        Extended::Present => return Ok(()),
        Extended::Manual(path) => {
            format!(
                "add `{AUTHORING}` to `extends` in {} by hand",
                path.display()
            )
        }
    };
    authored.note = format!("{said}; {}", authored.note);
    Ok(())
}

/// `metadata.name` of a `Rule` document.
fn document_id(document: &Value) -> Result<String> {
    if document.get("kind").and_then(Value::as_str) != Some("Rule") {
        return Err("the document must be a `Rule` (`kind: Rule`)".into());
    }
    document
        .pointer("/metadata/name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "the document needs `metadata.name`, the rule id".into())
}

/// Refuses a rule name that could name a file outside `.lighthouse/rules`.
fn checked_name(name: &str) -> Result<()> {
    if Catalog::local_name_ok(name) {
        return Ok(());
    }
    Err(format!(
        "`{name}` is not a valid rule name: lowercase letters, digits, `.`, `_` and `-`, starting with a letter or digit, without `..`"
    )
    .into())
}

fn locked(session: &Session) -> Result<Locked> {
    let lock = lock(&session.root)?;
    let files = local_files(&session.root)?;
    let local = files
        .clone()
        .map(|files| Catalog::from_local(files, session.comp.cel()))
        .transpose()?;
    Ok(Locked {
        session: session.with_local(local)?,
        files: files.unwrap_or_default(),
        _lock: lock,
    })
}

/// Serializes authoring in a project, across threads and processes.
fn lock(root: &Path) -> Result<File> {
    let path = root.join(STATE_DIR).join(LOCK_FILE);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let file = File::options().create(true).append(true).open(&path)?;
    file.lock()?;
    Ok(file)
}

/// Validates and tests the candidate layer, then writes it.
fn commit(
    session: &Session,
    id: &str,
    name: &str,
    mut doc: Value,
    duplicates: Option<Vec<Duplicate>>,
    by: &Attribution,
) -> Result<Authored> {
    let created = duplicates.is_some();
    let duplicates = duplicates.unwrap_or_default();
    ensure_uid(&mut doc);
    let root = session.root.clone();
    let text = canonical(&layer(session, name, &doc)?, id)?;
    // The candidate is the one `rule check` makes of the same document.
    let (candidate, _) = overlay(session, Target::Document(doc.clone()))?;
    let (mut check, test, ran) = examine(&candidate, id, Detail::Compact, false)?;
    if !test.failures.is_empty() {
        return Err(format!(
            "`{id}` was not written, its examples fail:\n{}",
            test.failures.join("\n")
        )
        .into());
    }
    let before = match (created, check.contradicted()) {
        (false, true) => Some(examine(session, id, Detail::Compact, false)?.0),
        _ => None,
    };
    let found = check.introduced_since(before.as_ref());
    if !found.is_empty() {
        return Err(Refused::new(&check, &found, before.as_ref()).into());
    }
    if !created {
        compare_versions(&mut check, session, &candidate, ran)?;
    }
    let dir = local_dir(&root);
    Catalog::write_local(&dir, name, &text)?;
    let mut note = "enable the rule with `extends = [\"local/recommended\"]` or an entry in [spec.rules] if it is not on yet".to_owned();
    let uid = doc
        .pointer("/metadata/uid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let settled = settle_derived(session, &doc, &uid, created, by)?;
    if created {
        record_proposal(session, &uid, id, &duplicates)?;
    }
    if let Some(told) = check.notice() {
        note = format!("{told}; {note}");
    }
    if !duplicates.is_empty() {
        let names: Vec<&str> = duplicates.iter().map(|d| d.id.as_str()).collect();
        note = format!(
            "possible duplicate of {}: a person decides whether to keep both; {note}",
            names.join(", ")
        );
    }
    Ok(Authored {
        id: id.to_owned(),
        path: dir.join(file_name(name)),
        created,
        test,
        note,
        duplicates,
        signals: settled.signals,
        unknown_signals: settled.unknown,
    })
}

/// Gives a rule written before uids existed the one it keeps from now on.
fn ensure_uid(doc: &mut Value) {
    if let Some(metadata) = doc.get_mut("metadata").and_then(Value::as_object_mut) {
        metadata
            .entry("uid")
            .or_insert_with(|| Value::String(new_uid()));
    }
}

/// The text written to disk: the typed document, so that keys come in the
/// schema's order and the file starts with the schema comment.
fn canonical(local: &Catalog, id: &str) -> Result<String> {
    let rule = local
        .rule(id)
        .ok_or_else(|| format!("`{id}` is not in the candidate layer"))?;
    Ok(Catalog::rule_text(rule))
}

fn file_name(name: &str) -> String {
    format!("{name}.yaml")
}

fn parse(text: &str) -> Result<Value> {
    Ok(serde_norway::from_str(text)?)
}
