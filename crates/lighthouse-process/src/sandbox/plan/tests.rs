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
    let root = dir.path().canonicalize().unwrap();
    let script_path = root.join("agent.sh");
    fs::write(&script_path, "true").unwrap();
    let link = root.join("link.sh");
    std::os::unix::fs::symlink(&script_path, &link).unwrap();
    let socket = root.join("s.sock");
    let _listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();

    assert_eq!(script(&script_path), Some(script_path.clone()));
    assert_eq!(script(&link), Some(script_path.clone()));
    assert_eq!(script(&root), None);
    assert_eq!(script(Path::new("agent.sh")), None);
    assert_eq!(script(&root.join("missing")), None);
    assert_eq!(script(&socket), None);
}

#[test]
fn a_script_named_through_a_symlink_below_a_mask_is_bound_at_that_path_too() {
    let mask = paths(&["/tmp"]);
    let alias = |target: &str, path: &str| Alias {
        target: PathBuf::from(target),
        path: PathBuf::from(path),
    };
    let scripts = vec![
        alias("/tmp/a/agent.sh", "/tmp/b/link.sh"),
        alias("/tmp/a/agent.sh", "/tmp/a/agent.sh"),
        alias("/tmp/a/agent.sh", "/home/u/link.sh"),
        alias("/tmp/a/agent.sh", "/tmp/p/link.sh"),
        alias("/tmp/a/agent.sh", "/tmp/b/link.sh"),
    ];

    let aliases = aliased(scripts, &paths(&["/tmp/p"]), &[], &mask);

    assert_eq!(aliases, [alias("/tmp/a/agent.sh", "/tmp/b/link.sh")]);
}

#[test]
fn a_file_of_the_command_line_that_a_denial_hides_is_not_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join(".ssh")).unwrap();
    let key = root.join(".ssh/id");
    fs::write(&key, "secret").unwrap();
    let env_file = root.join(".env");
    fs::write(&env_file, "KEY=1").unwrap();
    let plain = root.join("agent.sh");
    fs::write(&plain, "true").unwrap();
    let link = root.join("link");
    std::os::unix::fs::symlink(&key, &link).unwrap();
    let deny = [
        Denied {
            path: root.join(".ssh"),
            dir: true,
        },
        Denied {
            path: env_file.clone(),
            dir: false,
        },
    ];
    let argv = [&link, &key, &env_file, &plain].map(|p| p.display().to_string());

    let found = scripts(&argv, &deny);

    assert_eq!(
        found,
        [Alias {
            target: plain.clone(),
            path: plain
        }]
    );
}
