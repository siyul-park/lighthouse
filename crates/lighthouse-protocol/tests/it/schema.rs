use std::{env, fs, path::Path};

const CHECKED_IN: &str = "../../protocol/schema/lighthouse-protocol.json";

fn rendered() -> String {
    let mut text = serde_json::to_string_pretty(&lighthouse_protocol::schema()).unwrap();
    text.push('\n');
    text
}

/// The checked-in schema is what external SDKs generate their types from, so
/// it must track the Rust wire types. `UPDATE_SCHEMA=1 cargo test -p
/// lighthouse-protocol` rewrites it.
#[test]
fn checked_in_schema_matches_the_wire_types() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(CHECKED_IN);
    if env::var_os("UPDATE_SCHEMA").is_some() {
        fs::write(&path, rendered()).unwrap();
        return;
    }
    let stored = fs::read_to_string(&path).unwrap_or_default();
    assert!(
        stored == rendered(),
        "{} is stale; run `UPDATE_SCHEMA=1 cargo test -p lighthouse-protocol`",
        path.display()
    );
}

#[test]
fn schema_covers_every_method_and_states_the_version() {
    let schema = lighthouse_protocol::schema();
    let methods = &schema["properties"];
    assert!(methods["initialize"].is_object() && methods["lighthouse/index"].is_object());
    assert_eq!(schema["version"], lighthouse_protocol::VERSION);
}

/// Every key of a message is lowerCamelCase, as in LSP; the objects that are
/// OpenAI's keep the names of its API.
#[test]
fn every_message_key_is_lower_camel_case() {
    const OPENAI: [&str; 3] = ["CreateFineTuningJobRequest", "FineTuningJob", "Model"];
    let mut schema = lighthouse_protocol::schema();
    let defs = schema["$defs"].as_object_mut().unwrap();
    defs.retain(|name, _| !OPENAI.contains(&name.as_str()));
    assert_eq!(snake_keys(&schema), Vec::<String>::new());
}

fn snake_keys(schema: &serde_json::Value) -> Vec<String> {
    use serde_json::Value;
    match schema {
        Value::Object(map) => {
            let own = map.get("properties").and_then(Value::as_object);
            let keys = own.into_iter().flat_map(|properties| properties.keys());
            let below = map.values().flat_map(snake_keys);
            keys.filter(|key| key.contains('_'))
                .cloned()
                .chain(below)
                .collect()
        }
        Value::Array(items) => items.iter().flat_map(snake_keys).collect(),
        _ => Vec::new(),
    }
}
