use super::*;

fn paths(texts: &[&str]) -> Vec<PathBuf> {
    texts.iter().map(PathBuf::from).collect()
}

#[test]
fn a_path_below_a_mask_is_read_again_once_unless_it_is_written() {
    let mask = paths(&["/run", "/tmp"]);

    assert_eq!(
        exposed(
            &paths(&["/tmp/p", "/tmp/a.sh", "/tmp/p"]),
            &paths(&["/tmp/s"]),
            &mask
        ),
        paths(&["/tmp/p", "/tmp/a.sh"])
    );
    assert!(exposed(&paths(&["/tmp/p/src"]), &paths(&["/tmp/p"]), &mask).is_empty());
    assert!(exposed(&paths(&["/home/u/p"]), &[], &mask).is_empty());
}

#[test]
fn only_an_absolute_regular_file_of_the_command_line_is_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let script = dir.path().join("agent.sh");
    fs::write(&script, "true").unwrap();

    assert!(is_file(&script));
    assert!(!is_file(dir.path()));
    assert!(!is_file(Path::new("agent.sh")));
    assert!(!is_file(&dir.path().join("missing")));
    let socket = dir.path().join("s.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    assert!(!is_file(&socket));
}
