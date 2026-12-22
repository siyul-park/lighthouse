//! The `siblings` of a file, the other files of its directory, and the lists a
//! provider states of a file.

use std::path::Path;

use lighthouse_model::ucm::File;
use serde_json::{Value, json};

use super::Builder;
use crate::base;

impl Builder<'_> {
    /// The attributes of a file that a provider states or that name other files:
    /// `blocks`, `edition` and `siblings`, each when a check reads it.
    pub(super) fn file_fields(&self, value: &mut Value, file: &File) {
        if self.needs.field("blocks")
            && let Some(list) = self.provider_list(file, "blocks")
        {
            value["blocks"] = list;
        }
        if self.needs.field("edition")
            && let Some(edition) = file.attributes.get("edition")
        {
            value["edition"] = edition.clone();
        }
        if self.needs.field("siblings") {
            value["siblings"] = self.siblings_of(file);
        }
    }

    /// A list a provider states in the file attribute `name` (the `const` and
    /// `var` declarations as `blocks`): empty when it states none for a language that has
    /// the attribute, and none for a language that has not.
    pub(super) fn provider_list(&self, file: &File, name: &str) -> Option<Value> {
        file.attributes.get(name).cloned().or_else(|| {
            self.needs
                .offered(name, file.analysis_language())
                .then(|| json!([]))
        })
    }

    /// `[{path, stem, test}]`: the other files of the directory, ascending by
    /// path.
    fn siblings_of(&self, file: &File) -> Value {
        let dir = file.path.parent().unwrap_or(Path::new(""));
        let mut found: Vec<&File> = self
            .project
            .files_in(dir)
            .filter(|f| f.path != file.path)
            .collect();
        found.sort_by(|a, b| a.path.cmp(&b.path));
        found
            .into_iter()
            .map(|f| {
                json!({
                    "path": f.path.to_string_lossy(),
                    "stem": base::file_stem(self.project, &f.path),
                    "test": f.test,
                })
            })
            .collect()
    }
}
