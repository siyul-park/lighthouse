//! The sandbox through the binary: a command check cannot read the secrets of
//! the home it runs for, cannot write there, and reaches the network only
//! through the hosts the project lists; and turning the sandbox off, or
//! changing what it allows, needs no trust step. The "internet" is a server on
//! the loopback of the test.

use crate::support::{lighthouse, write};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

use predicates::prelude::*;
use tempfile::TempDir;

use crate::{
    checks::{project, rule},
    fix::{UPPERCASE, text_project},
};

const LOCAL_FILE: &str = ".lighthouse/local.toml";

/// What a check finds out about its surroundings: whether it reads the secret
/// and an ordinary file of the home, whether it writes there, and what it
/// gets from the server through the proxy and past it.
const SURVEY: &str = r#"secret=$(cat "$HOME/.ssh/id_fake" 2>/dev/null); plain=$(cat "$HOME/plain.txt" 2>/dev/null); touch "$HOME/pwned" 2>/dev/null; wrote=$(ls "$HOME/pwned" 2>/dev/null); via=$(curl -s --max-time 5 "http://127.0.0.1:$PORT/"); direct=$(curl -s --noproxy '*' --max-time 3 "http://127.0.0.1:$PORT/"); echo "$1:1: secret=[$secret] plain=[$plain] wrote=[$wrote] via=[$via] direct=[$direct]"; exit 1"#;

/// A server on the loopback that answers every request `ok`; its port.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for connection in listener.incoming() {
            let Ok(mut connection) = connection else {
                continue;
            };
            thread::spawn(move || {
                let mut request = [0_u8; 1024];
                let _ = connection.read(&mut request);
                let _ = connection.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            });
        }
    });
    port
}

fn local(dir: &TempDir, text: &str) {
    write(dir.path(), LOCAL_FILE, text);
}

/// A project whose check runs `SURVEY` against the server on `port`,
/// which the project lets the programs reach; and the home they run for.
fn surveyed(port: u16) -> (TempDir, TempDir) {
    let script = SURVEY.replace("$PORT", &port.to_string());
    let dir = project(&rule(&format!(
        "  check:\n    type: command\n    command: [sh, -c, {script:?}, sh, \"{{{{ request.file.path }}}}\"]\n"
    )));
    write(
        dir.path(),
        "lighthouse.toml",
        lighthouse_test_support::project(&format!(
            "plugins = []\n[rules]\n\"local/probe\" = \"error\"\n[sandbox]\nnetwork = [\"127.0.0.1:{port}\"]\n"
        )),
    );
    let home = tempfile::tempdir().unwrap();
    write(home.path(), ".ssh/id_fake", "FAKE-KEY\n");
    write(home.path(), "plain.txt", "visible\n");
    (dir, home)
}

#[test]
fn a_command_check_reads_but_the_secrets_writes_nowhere_and_reaches_only_the_listed_hosts() {
    let (dir, home) = surveyed(serve());

    let out = lighthouse(dir.path())
        .env("HOME", home.path())
        .arg("check")
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("secret=[] plain=[visible] wrote=[] via=[ok] direct=[]"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!home.path().join("pwned").exists());
}

#[test]
fn turning_the_sandbox_off_runs_with_full_access_and_every_run_says_so() {
    let dir = text_project(UPPERCASE);
    local(&dir, "[sandbox]\nenabled = false\n");

    lighthouse(dir.path())
        .arg("check")
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "sandbox off: programs run with your full access",
        ));
}

#[test]
fn changing_what_the_sandbox_allows_in_a_personal_file_does_not_stop_a_fix() {
    let dir = text_project(UPPERCASE);
    local(&dir, "[sandbox]\nenabled = false\n");
    let offered = |dir: &TempDir| {
        lighthouse(dir.path())
            .args(["check", "--fix", "--dry-run"])
            .assert()
            .stderr(predicate::str::contains("would fix local/shout"));
    };
    offered(&dir);

    local(
        &dir,
        "[sandbox]\nenabled = false\nnetwork = [\"api.test\"]\n",
    );
    offered(&dir);

    // Removing the personal file turns the sandbox back on, which needs a
    // sandbox that works here; the sandbox tests cover that path.
}

#[test]
fn without_a_home_a_sandboxed_program_is_not_run_for_the_secrets_cannot_be_located() {
    let (dir, _home) = surveyed(serve());

    let out = lighthouse(dir.path())
        .env_remove("HOME")
        .arg("check")
        .output()
        .unwrap();

    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        said.contains("cannot locate the user's secrets: HOME is not set"),
        "{said}"
    );
    assert!(!said.contains("plain=[visible]"), "{said}");
}

#[test]
fn a_check_writes_a_place_outside_its_own_only_when_the_project_lists_it() {
    let script = r#"mkdir -p out && touch out/x && echo "$1:1: wr"ote; exit 1"#;
    let dir = project(&rule(&format!(
        "  check:\n    type: command\n    command: [sh, -c, {script:?}, sh, \"{{{{ request.file.path }}}}\"]\n"
    )));
    let ran = |dir: &TempDir| {
        let out = lighthouse(dir.path()).arg("check").output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };

    assert!(!ran(&dir).contains(": wrote"), "a place nobody listed");
    assert!(!dir.path().join("out/x").exists());

    write(
        dir.path(),
        "lighthouse.toml",
        lighthouse_test_support::project(
            "plugins = []\n[rules]\n\"local/probe\" = \"error\"\n[sandbox]\nwrite = [\"out\"]\n",
        ),
    );

    assert!(ran(&dir).contains(": wrote"), "a place the project listed");
    assert!(dir.path().join("out/x").exists());
}
