//! What a plugin answered to `initialize`, kept between runs: a run that
//! finds no file the plugin claims then never starts its process. The answer
//! is kept per identity of the plugin process, its build and environment, so
//! a rebuilt plugin, or one started otherwise, is asked again. Only
//! the newest file of a plugin outlives a cache over its size limit (see
//! `lighthouse_engine::cache`); nothing else is kept in a plugin's directory.

use std::{
    fs,
    path::{Path, PathBuf},
};

use lighthouse_model::write_atomic;
use lighthouse_protocol as wire;

/// Characters of the identity that name the kept file.
const KEY_CHARS: usize = 16;

/// Where the answer of one build of a plugin is kept.
pub(crate) struct Kept {
    base: PathBuf,
    path: PathBuf,
}

impl Kept {
    /// The place under `base` for the answer of the plugin `id` with this
    /// identity.
    pub(crate) fn of(base: &Path, id: &str, identity: &str) -> Self {
        let path = base
            .join(id)
            .join(format!("initialize-{}.json", &identity[..KEY_CHARS]));
        Self {
            base: base.to_owned(),
            path,
        }
    }

    /// The kept answer, when there is one that reads.
    pub(crate) fn read(&self) -> Option<wire::InitializeResult> {
        let text = fs::read_to_string(&self.path).ok()?;
        serde_json::from_str(&text).ok()
    }

    /// Keeps `result`. The answer is only a shortcut: when it cannot be kept
    /// the plugin is asked again next time, so a failure is not reported.
    pub(crate) fn write(&self, result: &wire::InitializeResult) {
        let Ok(text) = serde_json::to_string(result) else {
            return;
        };
        let Some(dir) = self.path.parent() else {
            return;
        };
        let ignore = self.base.join(".gitignore");
        let made = fs::create_dir_all(dir).and_then(|()| {
            if ignore.exists() {
                Ok(())
            } else {
                fs::write(&ignore, "*\n")
            }
        });
        if made.is_ok() {
            let _ = write_atomic(&self.path, &text);
        }
    }
}
