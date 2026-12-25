//! The documents a project configures: templates of the project over its
//! catalog.

use std::{fs, path::Path};

use crate::fixture::{project_with, session, write};

const STATES: &str = "{% for rule in rules if rule.pack in [\"core\", \"local\"] %}{{ rule.id }} {{ rule.state }}\n{% endfor %}";

/// A project with one document, `docs/out.md`, rendered from `template`.
fn documented(extra: &str, template: &str) -> tempfile::TempDir {
    let dir = project_with(
        "warn",
        &format!(
            "{extra}\n[[docs]]\npath = \"docs/out.md\"\ntemplate = \"docs/out.md.j2\"\npacks = [\"core\", \"local\"]\n"
        ),
    );
    write(dir.path(), "docs/out.md.j2", template);
    dir
}

fn render(dir: &Path) -> Result<String, String> {
    let documents =
        lighthouse_session::configured_docs(&session(dir)).map_err(|e| e.to_string())?;
    Ok(documents[Path::new("docs/out.md")].clone())
}

#[test]
fn configured_docs() {
    // `local/short` is set; `core/max-lines` is turned off; `core/max-len` is
    // off but for the files an override names; `core/directive-reason` is not
    // mentioned.
    let dir = documented(
        "\"core/max-lines\" = \"off\"\n\"core/max-len\" = \"off\"\n[[overrides]]\nfiles = [\"a.*\"]\nrules = { \"core/max-len\" = \"warn\" }\n",
        STATES,
    );

    let text = render(dir.path()).unwrap();

    for line in [
        "local/short checked",
        "core/max-lines off",
        "core/max-len checked",
        "core/directive-reason unchecked",
    ] {
        assert!(text.lines().any(|l| l == line), "{line}: {text}");
    }
    assert!(text.ends_with('\n') && !text.ends_with("\n\n"), "{text:?}");
    assert!(
        !dir.path().join("docs/out.md").exists(),
        "rendering writes nothing"
    );
}

#[test]
fn a_document_without_packs_lists_the_packs_with_a_checked_rule() {
    let dir = project_with(
        "warn",
        "[[docs]]\npath = \"docs/out.md\"\ntemplate = \"docs/out.md.j2\"\n",
    );
    write(
        dir.path(),
        "docs/out.md.j2",
        "{% for pack in packs %}{{ pack.id }}\n{% endfor %}",
    );

    assert_eq!(render(dir.path()).unwrap(), "local\n");
}

#[test]
fn a_template_reads_the_params_the_project_sets() {
    let dir = documented(
        "\"core/max-lines\" = { level = \"warn\", params = { max = 7 } }\n",
        "{% for rule in rules if rule.id == \"core/max-lines\" %}{% for p in rule.params %}{{ p.name }} {{ p.default | json }} {{ p.value | json }}\n{% endfor %}{% endfor %}",
    );

    let text = render(dir.path()).unwrap();

    assert!(
        text.lines()
            .any(|l| l.starts_with("max ") && l.ends_with(" 7")),
        "{text}"
    );

    let bad = documented(
        "\"core/max-lines\" = { level = \"warn\", params = { nope = 7 } }\n",
        STATES,
    );
    let error = render(bad.path()).unwrap_err();
    assert!(error.contains("nope"), "{error}");
}

#[test]
fn a_document_says_what_is_wrong_with_it() {
    let missing = documented("", STATES);
    fs::remove_file(missing.path().join("docs/out.md.j2")).unwrap();
    assert_eq!(
        render(missing.path()).unwrap_err(),
        "docs/out.md.j2: No such file or directory"
    );

    let broken = documented("", "line\n{{ packs[0].titel }}");
    assert!(
        render(broken.path())
            .unwrap_err()
            .starts_with("docs/out.md.j2:2:4: undefined value"),
        "{:?}",
        render(broken.path())
    );

    let unknown = project_with(
        "warn",
        "[[docs]]\npath = \"docs/out.md\"\ntemplate = \"t.j2\"\npacks = [\"nope\"]\n",
    );
    write(unknown.path(), "t.j2", "x");
    let error = render(unknown.path()).unwrap_err();
    assert!(
        error.starts_with("`docs[0].packs`: unknown pack `nope` (one of core"),
        "{error}"
    );
}

#[cfg(unix)]
#[test]
fn contained() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("t.j2"), "stolen").unwrap();
    let dir = documented("", STATES);

    let root = dir.path();
    assert!(lighthouse_session::contained(root, "docs/out.md.j2").is_ok());
    assert!(lighthouse_session::contained(root, "new/deep/out.md").is_ok());

    // A template that is a link out of the root is refused, and so is an
    // output under a directory that is.
    std::os::unix::fs::symlink(outside.path().join("t.j2"), root.join("link.j2")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("away")).unwrap();
    for escape in ["link.j2", "away/out.md"] {
        let error = lighthouse_session::contained(root, escape)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("outside the project root"),
            "{escape}: {error}"
        );
    }
    fs::remove_file(root.join("docs/out.md.j2")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("t.j2"), root.join("docs/out.md.j2")).unwrap();
    assert!(
        render(root)
            .unwrap_err()
            .contains("outside the project root")
    );
}

#[cfg(unix)]
#[test]
fn a_document_cannot_be_a_link_or_lie_behind_one_or_be_the_file_of_another() {
    let outside = tempfile::tempdir().unwrap();
    let dir = documented("", STATES);
    let root = dir.path();
    let write_with = |entries: &str| {
        let config = lighthouse_test_support::project(&format!(
            "[rules]\n\"local/short\" = \"warn\"\n{entries}"
        ));
        fs::write(root.join("lighthouse.toml"), config).unwrap();
    };
    let entry = |path: &str| {
        format!("[[docs]]\npath = \"{path}\"\ntemplate = \"docs/out.md.j2\"\npacks = [\"local\"]\n")
    };
    std::os::unix::fs::symlink(root.join("lighthouse.toml"), root.join("tolink.md")).unwrap();
    std::os::unix::fs::symlink(outside.path(), root.join("away")).unwrap();
    std::os::unix::fs::symlink(root.join("docs"), root.join("alias")).unwrap();
    let error = |entries: String| {
        write_with(&entries);
        render_all(root).unwrap_err()
    };

    assert!(error(entry("tolink.md")).contains("`docs[0].path` `tolink.md` is a link"));
    assert!(error(entry("away/out.md")).contains("outside the project root"));
    let twice = error(entry("docs/out.md") + &entry("alias/out.md"));
    assert!(
        twice.contains("`docs[1].path` `alias/out.md` is the file of `docs[0]`"),
        "{twice}"
    );
}

#[test]
fn a_template_that_is_a_link_to_a_file_not_ending_in_j2_is_refused() {
    let dir = documented("", STATES);
    fs::write(dir.path().join("docs/plain.txt"), STATES).unwrap();
    fs::remove_file(dir.path().join("docs/out.md.j2")).unwrap();
    std::os::unix::fs::symlink(
        dir.path().join("docs/plain.txt"),
        dir.path().join("docs/out.md.j2"),
    )
    .unwrap();

    assert_eq!(
        render(dir.path()).unwrap_err(),
        "docs/out.md.j2: resolves to `plain.txt`, which does not end in .j2"
    );
}

#[test]
fn a_template_over_64_kib_is_refused_before_it_is_read_whole() {
    let dir = documented("", &" ".repeat(64 * 1024 + 1));

    assert_eq!(
        render(dir.path()).unwrap_err(),
        "docs/out.md.j2: the template is larger than 64 KiB"
    );
}

fn render_all(dir: &Path) -> Result<(), String> {
    lighthouse_session::configured_docs(&session(dir))
        .map(|_| ())
        .map_err(|e| e.to_string())
}
