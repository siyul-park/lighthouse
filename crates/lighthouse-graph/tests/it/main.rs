mod bench;
mod concurrency;
mod db;
mod decided;
mod differential;
mod fanout;
mod persistence;
mod pool;
mod reads;
mod retained;
mod scenarios;
mod toy;

use lighthouse_graph::{Graph, Options};

/// The graph kept at `path`, verifying no node again.
pub fn open(path: &std::path::Path) -> Graph {
    let options = Options {
        verify: 0,
        ..Options::default()
    };
    Graph::open(path, options).expect("open")
}
