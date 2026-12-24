//! The file kinds of the graph, pulled through `ProjectFiles::walk`.

use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{Duration, SystemTime},
};

use lighthouse_graph::{Durability, Graph, Options};
use lighthouse_protocol::hash;
use lighthouse_spec::{
    CONTENT, Content, FILES, Held, OVERLAY, ProjectFiles, ROOT, Readable, STAT, TREE,
};

fn graph() -> Graph {
    Graph::in_memory(Options::default()).unwrap()
}

/// A graph that holds `dir` as the root and the `stat` of what is under it.
fn graph_over(dir: &Path, files: &[&str]) -> Graph {
    let mut graph = graph();
    let root = lighthouse_spec::key(dir);
    graph
        .set_input(&ROOT, &(), root, Durability::Static)
        .unwrap();
    for file in files {
        let stat = lighthouse_spec::Stat::of(&fs::symlink_metadata(dir.join(file)).unwrap());
        graph
            .set_input(
                &STAT,
                &(*file).to_owned(),
                Some((stat, None)),
                Durability::Volatile,
            )
            .unwrap();
    }
    graph
}

#[test]
fn content() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    fs::write(dir.path().join("b.bin"), [0xff, 0xfe, 0x00]).unwrap();
    let mut graph = graph_over(dir.path(), &["a.txt", "b.bin"]);

    let text = graph.query(&CONTENT, &"a.txt".to_owned()).unwrap();
    let binary = graph.query(&CONTENT, &"b.bin".to_owned()).unwrap();
    let gone = graph.query(&CONTENT, &"gone.txt".to_owned()).unwrap();
    graph
        .set_input(
            &OVERLAY,
            &"a.txt".to_owned(),
            Some(Content::of_text("edited")),
            Durability::Volatile,
        )
        .unwrap();
    let overlaid = graph.query(&CONTENT, &"a.txt".to_owned()).unwrap();

    assert_eq!(text.readable, Readable::Text);
    assert_eq!(text.sha256, hash::sha256("hello"));
    assert_eq!(binary.readable, Readable::NotUtf8);
    assert_eq!(gone.readable, Readable::Missing);
    assert_eq!(overlaid.text.as_deref(), Some("edited"));
}

#[test]
fn content_of_text() {
    let content = Content::of_text("hello");

    assert_eq!(content.readable, Readable::Text);
    assert_eq!(content.text.as_deref(), Some("hello"));
    assert_eq!(content.sha256, hash::sha256("hello"));
    assert_eq!(content.blake3, *blake3::hash(b"hello").as_bytes());
}

#[test]
fn held() {
    let held = Held::default();

    assert!(held.overlaid().is_empty());
}

#[test]
fn held_overlaid() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "disk").unwrap();
    let project = ProjectFiles::new(dir.path(), &[]).unwrap();
    let (mut graph, mut held) = (graph(), Held::default());
    let overlay = |text: &str| BTreeMap::from([("a.txt".into(), text.to_owned())]);

    project
        .walk(&mut graph, &mut held, &overlay("edit"))
        .unwrap();
    let during = held.overlaid().clone();
    let shown = graph.query(&CONTENT, &"a.txt".to_owned()).unwrap();
    project
        .walk(&mut graph, &mut held, &BTreeMap::new())
        .unwrap();
    let after = graph.query(&CONTENT, &"a.txt".to_owned()).unwrap();

    assert_eq!(during.iter().collect::<Vec<_>>(), ["a.txt"]);
    assert_eq!(shown.text.as_deref(), Some("edit"));
    assert!(held.overlaid().is_empty());
    assert_eq!(after.sha256, hash::sha256("disk"), "the overlay is unset");
}

#[test]
fn held_overlaid_adds_a_file_to_a_directory_the_project_has() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(dir.path().join("src/a.txt"), "disk").unwrap();
    let project = ProjectFiles::new(dir.path(), &[]).unwrap();
    let (mut graph, mut held) = (graph(), Held::default());
    let new = |paths: &[&str]| {
        paths
            .iter()
            .map(|path| (std::path::PathBuf::from(path), "new".to_owned()))
            .collect::<BTreeMap<_, _>>()
    };
    let listed = |graph: &Graph| graph.query(&FILES, &()).unwrap().as_ref().clone();

    let walked = project
        .walk(
            &mut graph,
            &mut held,
            &new(&["src/b.txt", "src/a.txt", "gone/c.txt"]),
        )
        .unwrap();
    assert_eq!(listed(&graph), ["src/a.txt", "src/b.txt"]);
    let walked: Vec<_> = walked
        .listing
        .files
        .iter()
        .map(|f| f.to_str().unwrap())
        .collect();
    assert_eq!(walked, ["src/a.txt", "src/b.txt"]);
    let added = graph.query(&CONTENT, &"src/b.txt".to_owned()).unwrap();
    assert_eq!(added.text.as_deref(), Some("new"));
    assert!(!dir.path().join("src/b.txt").exists());

    project
        .walk(&mut graph, &mut held, &BTreeMap::new())
        .unwrap();
    assert_eq!(
        listed(&graph),
        ["src/a.txt"],
        "the added file is gone with its overlay"
    );
}

/// A project whose files are old enough to be trusted, so that a walk of it
/// starts no revision of its own, and the store of its graph.
struct Stored {
    dir: tempfile::TempDir,
    store: tempfile::TempDir,
}

/// What one process read of a [`Stored`] project.
struct Seen {
    a: String,
    files: Vec<String>,
    executed: Vec<String>,
}

impl Stored {
    fn new() -> Self {
        let project = Self {
            dir: tempfile::tempdir().unwrap(),
            store: tempfile::tempdir().unwrap(),
        };
        project.write("a.txt", "disk");
        project
    }

    /// Writes a file an hour ago, as the directory that holds it.
    fn write(&self, name: &str, text: &str) {
        let path = self.dir.path().join(name);
        fs::write(&path, text).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3600);
        for path in [path.as_path(), self.dir.path()] {
            fs::File::open(path).unwrap().set_modified(old).unwrap();
        }
    }

    /// A process of its own that walks with `overlays`, reads, and commits.
    fn process(&self, overlays: &[(&str, &str)]) -> Seen {
        let at = self.store.path().join("graph.db");
        let mut graph = Graph::open(&at, Options::default()).unwrap();
        let overlays = overlays
            .iter()
            .map(|(path, text)| (path.into(), (*text).to_owned()))
            .collect::<BTreeMap<_, _>>();
        ProjectFiles::new(self.dir.path(), &[])
            .unwrap()
            .walk(&mut graph, &mut Held::default(), &overlays)
            .unwrap();
        let content = graph.query(&CONTENT, &"a.txt".to_owned()).unwrap();
        graph.query(&TREE, &String::new()).unwrap();
        let files = graph.query(&FILES, &()).unwrap().as_ref().clone();
        graph.commit().unwrap();
        Seen {
            a: content.sha256.clone(),
            files,
            executed: graph.take_executed(),
        }
    }
}

#[test]
fn an_overlay_does_not_outlive_its_process() {
    let project = Stored::new();
    let plain = project.process(&[]);

    let overlaid = project.process(&[("a.txt", "edit"), ("b.txt", "new")]);
    let after = project.process(&[]);

    assert_eq!(overlaid.a, hash::sha256("edit"));
    assert_eq!(overlaid.files, ["a.txt", "b.txt"]);
    assert_eq!(after.a, plain.a, "the overlay of another process is read");
    assert_eq!(after.files, ["a.txt"], "the added file of another process");
    assert_eq!(
        after.executed, [""; 0],
        "the states of the disk are retained"
    );
}

#[test]
fn an_overlay_set_again_by_a_later_process_is_read() {
    let project = Stored::new();
    project.process(&[("a.txt", "edit"), ("b.txt", "new")]);
    // A change on disk, so that the plain process reads the disk again.
    project.write("c.txt", "disk");
    project.process(&[]);

    let again = project.process(&[("a.txt", "edit"), ("b.txt", "new")]);

    assert_eq!(again.a, hash::sha256("edit"));
    assert_eq!(again.files, ["a.txt", "b.txt", "c.txt"]);
}

#[test]
fn key() {
    assert_eq!(lighthouse_spec::key(Path::new("a/b.txt")), "a/b.txt");
    assert_eq!(lighthouse_spec::key(Path::new("")), "");
}

#[test]
fn text() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), "hello").unwrap();
    fs::write(dir.path().join("b.bin"), [0xff, 0xfe, 0x00]).unwrap();
    let mut graph = graph_over(dir.path(), &["a.txt", "b.bin"]);

    let read = lighthouse_spec::text(&graph, "a.txt").unwrap();
    let binary = lighthouse_spec::text(&graph, "b.bin").unwrap();
    graph
        .set_input(
            &OVERLAY,
            &"a.txt".to_owned(),
            Some(Content::of_text("edited")),
            Durability::Volatile,
        )
        .unwrap();
    let overlaid = lighthouse_spec::text(&graph, "a.txt").unwrap();

    assert_eq!(read.as_deref(), Some("hello"));
    assert_eq!(binary, None);
    assert_eq!(overlaid.as_deref(), Some("edited"));
}

#[test]
fn held_set_overlays() {
    let (mut graph, mut held) = (graph(), Held::default());
    let overlay = BTreeMap::from([("a.txt".into(), "edit".to_owned())]);

    held.set_overlays(&mut graph, &overlay).unwrap();
    let shown = graph.query(&CONTENT, &"a.txt".to_owned()).unwrap();
    held.set_overlays(&mut graph, &BTreeMap::new()).unwrap();

    assert_eq!(shown.text.as_deref(), Some("edit"));
    assert!(held.overlaid().is_empty());
}
