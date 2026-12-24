//! What a run reads of the project besides the queries of the graph: the
//! files as the model states them, which of them declare test code, and the
//! project's own documents. The planning of the files side by side asks
//! these of many threads, which a view of the graph does not serve.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use lighthouse_graph::{Error, Graph};
use lighthouse_model::ucm::{File, stated_files};
use lighthouse_plugin::Documents;
use lighthouse_protocol::Span;

#[derive(Debug, Default)]
pub(super) struct Stated {
    files: Vec<File>,
    tested: BTreeSet<PathBuf>,
    documents: Documents,
    shared: Vec<(PathBuf, Span)>,
}

impl Stated {
    /// What the graph states of the files, sorted by path.
    pub(super) fn of(graph: &Graph) -> Result<Self, Error> {
        let stated = stated_files(graph)?;
        // The graph lists the files as their keys sort, which is not how paths
        // sort: `a.rs` comes before `a/b.rs` as text, after it as a path.
        let (mut files, mut tested) = (Vec::with_capacity(stated.len()), BTreeSet::new());
        for (file, declares_tests) in stated {
            if declares_tests {
                tested.insert(file.path.clone());
            }
            files.push(file);
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Self {
            files,
            tested,
            documents: Documents::none(),
            shared: Vec::new(),
        })
    }

    /// The same with the project's own documents.
    pub(super) fn with_documents(self, documents: Documents) -> Self {
        Self { documents, ..self }
    }

    /// The same with the `shared` places of the host files.
    pub(super) fn with_shared(self, shared: Vec<(PathBuf, Span)>) -> Self {
        Self { shared, ..self }
    }

    /// The places of host files that more than one region stands on, as a
    /// YAML anchor and its alias: a finding there is said once.
    pub(super) fn shared(&self) -> &[(PathBuf, Span)] {
        &self.shared
    }

    /// The file at this exact project-relative path.
    pub(super) fn file(&self, path: &Path) -> Option<&File> {
        let at = self
            .files
            .binary_search_by(|file| file.path.as_path().cmp(path))
            .ok()?;
        self.files.get(at)
    }

    /// Whether the file declares test code, or is test code.
    pub(super) fn has_test_code(&self, path: &Path) -> bool {
        self.tested.contains(path)
    }

    /// Every file, sorted by path.
    pub(super) fn files(&self) -> &[File] {
        &self.files
    }

    /// The documents of the project that are not code, in file order.
    pub(super) fn documents(&self) -> &Documents {
        &self.documents
    }
}

#[cfg(test)]
mod tests;
