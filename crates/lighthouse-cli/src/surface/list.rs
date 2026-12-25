//! `--limit` on listings: the first N items and how many were left out.

/// A cut listing.
#[derive(Debug)]
pub(crate) struct Page<T> {
    pub(crate) items: Vec<T>,
    /// How many items `limit` left out.
    pub(crate) omitted: usize,
}

/// The first `limit` of `items`, or all of them.
pub(crate) fn page<T>(mut items: Vec<T>, limit: Option<usize>) -> Page<T> {
    let omitted = limit.map_or(0, |limit| items.len().saturating_sub(limit));
    items.truncate(items.len() - omitted);
    Page { items, omitted }
}

/// The line of a text listing that says what `--limit` left out; empty when
/// nothing was.
pub(crate) fn omitted_line(omitted: usize) -> String {
    if omitted == 0 {
        return String::new();
    }
    format!("... {omitted} more not shown (raise --limit)\n")
}
