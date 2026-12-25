//! Resources: the catalog index, one rendered rule, the effective config.

use std::path::Path;

use lighthouse_session::environment::User;
use lighthouse_session::{Session, catalog_index, config_summary, rule_text};
use rmcp::model::{Resource, ResourceTemplate};

const CATALOG: &str = "lighthouse://catalog";
const CONFIG: &str = "lighthouse://config";
const RULES: &str = "lighthouse://rules/";
const MARKDOWN: &str = "text/markdown";

pub(crate) fn list() -> Vec<Resource> {
    vec![
        Resource::new(CATALOG, "catalog")
            .with_description("Index of the rule catalog: id, authored severity, status (only `accepted` rules are enforced), title.")
            .with_mime_type("text/plain"),
        Resource::new(CONFIG, "config")
            .with_description("The effective configuration of this project.")
            .with_mime_type("application/json"),
    ]
}

pub(crate) fn templates() -> Vec<ResourceTemplate> {
    vec![
        ResourceTemplate::new(format!("{RULES}{{id}}"), "rule")
            .with_description(
                "One rule rendered as Markdown: intent, requirement, examples, exceptions. The id contains a slash, e.g. lighthouse://rules/design/exported-doc.",
            )
            .with_mime_type(MARKDOWN),
    ]
}

/// The text and MIME type of the resource at `uri`; `Err` names what is
/// wrong with the uri.
pub(crate) fn read(dir: &Path, uri: &str) -> Result<(String, &'static str), String> {
    let session =
        Session::load_or_default(dir, None, &User::current()).map_err(|e| e.to_string())?;
    if uri == CATALOG {
        return catalog_index(&session)
            .map(|text| (text, "text/plain"))
            .map_err(|e| e.to_string());
    }
    if uri == CONFIG {
        return config_summary(&session)
            .and_then(|summary| Ok(serde_json::to_string_pretty(&summary)?))
            .map(|text| (text, "application/json"))
            .map_err(|e| e.to_string());
    }
    let Some(id) = uri.strip_prefix(RULES) else {
        return Err(format!("unknown resource `{uri}`"));
    };
    rule_text(&session, id)
        .map(|text| (text, MARKDOWN))
        .map_err(|e| e.to_string())
}
