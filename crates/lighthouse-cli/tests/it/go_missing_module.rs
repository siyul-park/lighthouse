//! A Go package whose import could not be read since its module was not in the
//! module cache is read again once it is there, though no file of the project
//! moved.

use crate::support::{lighthouse, write};
use std::{path::Path, process::Command};
use tempfile::TempDir;

/// Writes the module `example.com/dep` as a module proxy serves it.
const PROXY: &str = r#"
import pathlib, sys, zipfile
v = pathlib.Path(sys.argv[1]); v.mkdir(parents=True)
mod = 'module example.com/dep\n\ngo 1.24\n'
(v/'list').write_text('v1.0.0\n'); (v/'v1.0.0.info').write_text('{"Version":"v1.0.0"}')
(v/'v1.0.0.mod').write_text(mod)
with zipfile.ZipFile(v/'v1.0.0.zip', 'w') as z:
    z.writestr('example.com/dep@v1.0.0/go.mod', mod)
    z.writestr('example.com/dep@v1.0.0/dep.go', '// Package dep is one.\npackage dep\n\n// One is one.\nfunc One() int { return 1 }\n')
"#;

/// Downloads the modules of the project at `dir` into the module cache `into`,
/// from the proxy at `proxy`.
fn download(dir: &Path, proxy: &Path, into: &Path) {
    let status = Command::new("go")
        .args(["mod", "download", "all"])
        .current_dir(dir)
        .env("GOMODCACHE", into)
        .env("GOPROXY", format!("file://{}", proxy.display()))
        .envs([("GOSUMDB", "off"), ("GOFLAGS", "-modcacherw")])
        .status()
        .unwrap();
    assert!(status.success());
}

#[test]
fn a_module_that_arrives_ends_the_gap_of_the_package_that_imports_it() {
    let (dir, outside) = (tempfile::tempdir().unwrap(), TempDir::new().unwrap());
    let proxy = outside.path().join("proxy");
    let served = Command::new("python3")
        .args(["-I", "-c", PROXY])
        .arg(proxy.join("example.com/dep/@v"))
        .status()
        .unwrap();
    assert!(served.success());
    let cache = outside.path().join("modules");
    write(
        &dir,
        "lighthouse.toml",
        lighthouse_test_support::project(&format!(
            "plugins = [{{ id = \"lang-go\", path = {:?} }}]\n[rules]\n\"design/complexity\" = \"warn\"\n[languages.go]\nenv = {{ GOMODCACHE = {cache:?}, GOPROXY = \"off\", GOSUMDB = \"off\", GOFLAGS = \"-modcacherw\" }}\n",
            lighthouse_test_support::lang_go()
        )),
    );
    write(
        &dir,
        "go.mod",
        "module example.com/app\n\ngo 1.24\n\nrequire example.com/dep v1.0.0\n",
    );
    write(
        &dir,
        "app.go",
        "// Package app is one.\npackage app\n\nimport \"example.com/dep\"\n\n// Two is two.\nfunc Two() int { return dep.One() + 1 }\n",
    );
    // go.sum is written through another module cache: the one the check reads
    // stays empty.
    download(dir.path(), &proxy, &outside.path().join("seed"));
    let status = || {
        let out = lighthouse(dir.path())
            .args(["check", "--no-store", "--format", "json"])
            .output()
            .unwrap();
        crate::support::records(&String::from_utf8(out.stdout).unwrap()).remove(0)["status"].clone()
    };
    assert_eq!(status(), "incomplete");

    download(dir.path(), &proxy, &cache);

    assert_eq!(status(), "clean");
}
