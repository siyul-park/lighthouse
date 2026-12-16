//! One-shot: a judgment log whose snapshots name the attributes of the finding
//! `facts` is rewritten to name them `attributes`.
//!
//! `cargo run -p lighthouse-store --example snapshot_attributes -- <judgments.jsonl>...`
//!
//! The id of a record is the hash of its spec, so a judgment whose snapshot
//! changes takes a new id, and the suppressions that name it follow. A line
//! that needs no change is written as it is.

use std::{collections::BTreeMap, env, fs, process::ExitCode};

use lighthouse_protocol::{canonical, hash};
use serde_json::{Value, json};

/// Bytes of the id of a record, as the log writes them.
const ID_BYTES: usize = 16;

fn main() -> ExitCode {
    let paths: Vec<String> = env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: snapshot_attributes <judgments.jsonl>...");
        return ExitCode::from(2);
    }
    for path in paths {
        match convert(&path) {
            Ok(changed) => println!("{path}: {changed} record(s) changed"),
            Err(why) => {
                eprintln!("{path}: {why}");
                return ExitCode::FAILURE;
            }
        }
    }
    ExitCode::SUCCESS
}

fn convert(path: &str) -> Result<usize, String> {
    let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
    let mut records: Vec<Value> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let record = serde_json::from_str(line).map_err(|e| format!("line {}: {e}", number + 1))?;
        records.push(record);
    }
    let mut renamed: BTreeMap<String, String> = BTreeMap::new();
    let mut changed = 0;
    for record in &mut records {
        if record["kind"] != "Judgment" {
            continue;
        }
        let Some(snapshot) = record["spec"]["snapshot"].as_object_mut() else {
            continue;
        };
        let Some(facts) = snapshot.remove("facts") else {
            continue;
        };
        snapshot.insert("attributes".to_owned(), facts);
        let old = record["metadata"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let id = hash::short_digest(&record["spec"], ID_BYTES);
        record["metadata"] = json!({ "name": id });
        renamed.insert(old, id);
        changed += 1;
    }
    for record in &mut records {
        if record["kind"] != "Suppression" {
            continue;
        }
        let Some(id) = record["spec"]["judgment"]
            .as_str()
            .and_then(|old| renamed.get(old))
            .cloned()
        else {
            continue;
        };
        record["spec"]["judgment"] = json!(id);
        record["metadata"] = json!({ "name": hash::short_digest(&record["spec"], ID_BYTES) });
        changed += 1;
    }
    if changed > 0 {
        let lines: Vec<String> = records.iter().map(canonical).collect();
        fs::write(path, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    }
    Ok(changed)
}
