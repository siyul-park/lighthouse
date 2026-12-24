//! The handshake and the registration of a plugin that is a script.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use lighthouse_plugin::{Plugin, Registry, Workspace};
use lighthouse_rpc::{RpcPlugin, StartOptions, register};
use serde_json::{Value, json};

use super::{
    config,
    fake::{Fake, T, index, ws},
    manifest,
};

#[test]
fn a_manifest_that_provides_the_languages_the_process_reports_is_accepted() {
    let fake = Fake::new("ok");
    let manifest = fake.path().join("lighthouse-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{text}[spec.provides]\nlanguages = [\"fake\"]\n"),
    )
    .unwrap();

    assert!(fake.connect(T).is_ok());
}

#[test]
fn a_manifest_that_provides_other_languages_than_the_process_reports_is_refused() {
    let fake = Fake::new("ok");
    let manifest = fake.path().join("lighthouse-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{text}[spec.provides]\nlanguages = [\"other\"]\n"),
    )
    .unwrap();

    let error = fake.connect(T).err().unwrap();

    assert!(
        error
            .to_string()
            .contains("provides languages [other], the process reports [fake]"),
        "{error}"
    );
}

#[test]
fn handshake_declares_languages_and_index_converts_the_result() {
    let fake = Fake::new("ok");
    let plugin = fake.connect(T).unwrap();
    let manifest = plugin.manifest();
    assert_eq!(
        (manifest.id.as_str(), manifest.version.as_str()),
        ("fake", "1.2")
    );
    let provider = plugin.languages().remove(0);
    assert_eq!(provider.manifest().id, "fake");
    assert_eq!(provider.manifest().globs, ["**/*.fake"]);
    assert_eq!(
        provider.manifest().capabilities,
        [lighthouse_model::ucm::Capability::SemanticReferences],
        "unknown capabilities are ignored"
    );
    let mut ws = Workspace::new(fake.path());
    ws.languages.insert(
        "fake".to_owned(),
        serde_json::from_value(json!({ "tags": ["x"] })).unwrap(),
    );
    ws.tests = ["b.fake".to_owned(), "other.txt".to_owned()].into();
    let indexed = index(provider.as_ref(), &ws, &["a.fake", "b.fake"]);
    assert_eq!(indexed.fragments.len(), 1);
    let kept = &indexed.fragments[0].files[0];
    assert_eq!(kept.path, Path::new("a.fake"));
    assert!(!kept.generated, "the host decides");
    assert_eq!(kept.language, "fake", "the engine's file data is kept");
    assert_eq!(indexed.fragments[0].modules[0].path, "m");
    assert_eq!(indexed.notices, ["from plugin"]);
    assert!(indexed.incomplete.iter().any(|i| i.reason == "half"));
    assert!(
        indexed
            .incomplete
            .iter()
            .any(|i| i.path.as_deref() == Some(Path::new("b.fake"))
                && i.reason.contains("no usable fragment"))
    );

    let request: Value =
        serde_json::from_str(&fs::read_to_string(fake.logs().join("log.request")).unwrap())
            .unwrap();
    let params = &request["params"];
    assert_eq!(params["language"], "fake");
    assert_eq!(
        params["project"]["root"],
        fake.path().to_string_lossy().as_ref()
    );
    assert_eq!(
        params["units"][0]["files"][0],
        json!({ "path": "a.fake", "digest": lighthouse_protocol::hash::sha256("") })
    );
    assert_eq!(
        params["tests"],
        json!(["b.fake"]),
        "those of the listed files"
    );
    assert_eq!(params["context"]["options"]["fake"]["tags"][0], "x");
    assert!(params["context"].get("overlays").is_none());
}

/// A native path of another system is spelled alike in every place of a request.
#[test]
fn a_request_spells_its_listed_files_and_tests_as_its_units_do() {
    let fake = Fake::new("empty");
    let provider = fake.provider(T);
    let mut ws = ws(&fake);
    ws.tests = [r"sub\b.fake".to_owned()].into();

    index(provider.as_ref(), &ws, &[r"sub\b.fake"]);

    let request: Value =
        serde_json::from_str(&fs::read_to_string(fake.logs().join("log.request")).unwrap())
            .unwrap();
    let params = &request["params"];
    assert_eq!(params["units"][0]["files"][0]["path"], "sub/b.fake");
    assert_eq!(params["files"], json!(["sub/b.fake"]));
    assert_eq!(params["tests"], json!(["sub/b.fake"]));
}

#[test]
fn dropping_the_plugin_sends_shutdown_then_exit() {
    let fake = Fake::new("ok");
    drop(fake.provider(T));
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fake.log().contains("exit") && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(fake.log(), "shutdown\nexit\n");
}

#[test]
fn handshake_refuses_other_protocol_versions_and_identities() {
    let message = |mode: &str| match Fake::new(mode).connect(T) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("{mode} connected"),
    };
    assert!(message("version").contains(&format!(
        "speaks protocol 9.9, lighthouse speaks {}",
        lighthouse_protocol::VERSION
    )));
    assert!(message("identity").contains("identifies itself as `other`"));
    let early = message("crash_at_init");
    assert!(early.contains("plugin `fake`"), "{early}");
}

#[test]
fn an_explicit_path_disambiguates_and_relative_commands_resolve_next_to_the_manifest() {
    let search = tempfile::tempdir().unwrap();
    manifest(&search.path().join("a"), "fake", "/does/not/exist");
    manifest(&search.path().join("b"), "fake", "/does/not/exist");
    let fake = Fake::new("ok");
    let project = tempfile::tempdir().unwrap();
    let toml = format!(
        "[{{ id = \"fake\", path = {:?}, timeout = \"30s\" }}]",
        fake.path().to_str().unwrap()
    );
    let mut registry = Registry::default();
    register(
        &mut registry,
        &config(&toml),
        project.path(),
        project.path(),
        &[search.path().to_owned()],
    )
    .unwrap();
    assert!(registry.has_plugin("fake"));
    assert_eq!(registry.languages().len(), 1);
}

#[test]
fn overlays_are_sent_with_the_request() {
    let fake = Fake::new("ok");
    let provider = fake.provider(T);
    let mut ws = Workspace::new(fake.path());
    ws.overlays.insert("a.fake".into(), "edited".to_owned());

    index(provider.as_ref(), &ws, &["a.fake"]);

    let text = fs::read_to_string(fake.logs().join("log.request")).unwrap();
    let sent: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(sent["params"]["context"]["overlays"][0]["path"], "a.fake");
    assert!(sent["params"]["context"].get("cache").is_none(), "{sent}");
}

#[test]
fn a_kept_answer_puts_the_start_of_the_process_off_to_its_first_request() {
    let fake = Fake::new("ok");
    let cache = tempfile::tempdir().unwrap();
    // The first start has to ask, and keeps the answer.
    drop(fake.connect_kept(cache.path()).unwrap());
    let asked = fake.log();
    assert!(asked.contains("shutdown"), "{asked}");

    // With the answer kept, the plugin is known without a process.
    let plugin = fake.connect_kept(cache.path()).unwrap();
    let provider = plugin.languages().remove(0);
    assert_eq!(provider.manifest().globs, ["**/*.fake"]);
    assert_eq!(plugin.manifest().version, "1.2");
    drop(provider);
    drop(plugin);
    assert_eq!(fake.log(), asked, "no process was started");
    assert!(!fake.logs().join("log.request").exists());

    // The first request starts it.
    let plugin = fake.connect_kept(cache.path()).unwrap();
    let provider = plugin.languages().remove(0);
    let indexed = index(provider.as_ref(), &ws(&fake), &["a.fake"]);
    assert_eq!(indexed.fragments.len(), 1, "{:?}", indexed.incomplete);
    assert!(fake.logs().join("log.request").exists());
}

#[test]
fn a_kept_answer_is_not_taken_when_a_file_the_plugin_is_started_with_changed() {
    let fake = Fake::new("ok");
    let cache = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("named"), "a").unwrap();
    let mut found = lighthouse_rpc::load(fake.path()).unwrap();
    found
        .resource
        .spec
        .runtime
        .as_mut()
        .unwrap()
        .args
        .push("named".to_owned());
    let options = StartOptions {
        cache: Some(cache.path()),
        ..StartOptions::default()
    };
    let connect = || drop(RpcPlugin::connect(&found, project.path(), T, &options).unwrap());
    connect();
    let asked = fake.log();
    connect();
    assert_eq!(fake.log(), asked, "the answer is kept");

    fs::write(project.path().join("named"), "ab").unwrap();
    connect();

    assert_ne!(fake.log(), asked, "the plugin was asked again");
}

#[test]
fn a_kept_answer_is_not_taken_for_a_plugin_that_was_rebuilt() {
    let fake = Fake::new("ok");
    let cache = tempfile::tempdir().unwrap();
    drop(fake.connect_kept(cache.path()).unwrap());
    let asked = fake.log();

    let script = fake.path().join("plugin.sh");
    let text = fs::read_to_string(&script).unwrap();
    fs::write(&script, format!("{text}\n# rebuilt\n")).unwrap();
    drop(fake.connect_kept(cache.path()).unwrap());

    assert_ne!(fake.log(), asked, "the rebuilt plugin was asked again");
}

#[test]
fn a_language_that_declares_comments_has_the_capability_the_host_derives() {
    use lighthouse_model::ucm::Capability;

    let fake = Fake::new("comments");
    let provider = fake.provider(T);
    let manifest = provider.manifest();
    assert_eq!(manifest.comments.line_comment.as_deref(), Some("//"));
    assert_eq!(manifest.comments.directive.as_deref(), Some("//"));
    assert!(manifest.capabilities.contains(&Capability::Comments));

    let plain = Fake::new("ok").provider(T);
    assert!(plain.manifest().comments.is_empty());
    assert!(
        !plain
            .manifest()
            .capabilities
            .contains(&Capability::Comments)
    );
}

#[test]
fn a_plugin_that_lists_the_derived_capability_or_declares_empty_tokens_is_refused() {
    let message = |mode: &str| match Fake::new(mode).connect(T) {
        Err(e) => e.to_string(),
        Ok(_) => panic!("{mode} connected"),
    };
    assert!(message("comments_listed").contains("lists the capability `comments`"));
    assert!(message("comments_empty").contains("`lineComment` is empty"));
}

#[test]
fn every_start_of_a_plugin_process_has_the_environment_the_manifests_declare() {
    let fake = Fake::new("crash");
    let manifest = fake.path().join("lighthouse-plugin.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        format!("{text}[spec.env]\nFAKE_DECLARED = \"manifest\"\nFAKE_OVERRIDDEN = \"manifest\"\n"),
    )
    .unwrap();
    let cache = tempfile::tempdir().unwrap();
    let config = config(&format!(
        "[{{ id = \"fake\", path = {:?} }}]",
        fake.path().to_str().unwrap()
    ));
    let host = [("FAKE_OVERRIDDEN".to_owned(), "host".to_owned())];
    let start = || {
        let options = StartOptions {
            cache: Some(cache.path()),
            env: &host,
        };
        let registry = Registry::default();
        let root = fake.path();
        lighthouse_rpc::start(&registry, &config, root, root, &[], &options).unwrap()
    };

    // A process started at once, then one put off until a request needs it,
    // each started again after it crashed.
    for _ in 0..2 {
        let started = start();
        let mut registry = Registry::default();
        started.register(&mut registry).unwrap();
        let provider = &registry.languages()[0].provider;
        index(provider.as_ref(), &ws(&fake), &["a.fake"]);
        started.revive();
        index(provider.as_ref(), &ws(&fake), &["a.fake"]);
    }

    assert_eq!(fake.environments(), ["manifest host"; 4]);
}

#[test]
fn another_environment_asks_the_plugin_again_and_changes_what_its_answers_are_kept_by() {
    let fake = Fake::new("ok");
    let cache = tempfile::tempdir().unwrap();
    let found = lighthouse_rpc::load(fake.path()).unwrap();
    let identity = |value: &str| {
        let env = [("FAKE_DECLARED".to_owned(), value.to_owned())];
        let options = StartOptions {
            cache: Some(cache.path()),
            env: &env,
        };
        let plugin = RpcPlugin::connect(&found, fake.path(), T, &options).unwrap();
        plugin.languages()[0].identity()
    };

    let first = identity("1");
    assert_eq!(identity("1"), first);
    assert_eq!(fake.environments().len(), 1, "the answer is kept");

    assert_ne!(identity("2"), first);
    assert_eq!(fake.environments().len(), 2, "the plugin was asked again");
}

/// A plugin whose launcher runs other files of its directory answers by them
/// too: editing one is another build.
#[test]
fn editing_a_file_beside_the_command_changes_what_its_answers_are_kept_by() {
    let fake = Fake::new("ok");
    let cache = tempfile::tempdir().unwrap();
    let module = fake.path().join("module.py");
    fs::write(&module, "A = 1\n").unwrap();
    let identity = || fake.connect_kept(cache.path()).unwrap().languages()[0].identity();

    let first = identity();
    assert_eq!(identity(), first);
    fs::write(&module, "A = 22\n").unwrap();

    assert_ne!(identity(), first);
}

/// A bare command is the program the `PATH` of the process finds: it has one
/// identity between starts, and another program found first is another build.
#[test]
fn a_bare_command_is_identified_by_the_program_the_path_finds() {
    let fake = Fake::new("ok");
    let cache = tempfile::tempdir().unwrap();
    let places = tempfile::tempdir().unwrap();
    let (first, second) = (places.path().join("first"), places.path().join("second"));
    let script = fs::read_to_string(fake.path().join("plugin.sh")).unwrap();
    let install = |place: &Path| {
        fs::create_dir_all(place).unwrap();
        lighthouse_test_support::executable(&place.join("fake-plugin"), &script);
    };
    install(&second);
    fs::write(
        fake.path().join("lighthouse-plugin.toml"),
        super::plugin_document(
            "fake",
            "fake-plugin",
            &format!("args = [\"ok\", {:?}]\n", fake.logs().join("log")),
        ),
    )
    .unwrap();
    let found = lighthouse_rpc::load(fake.path()).unwrap();
    let path = format!("{}:{}:/usr/bin:/bin", first.display(), second.display());
    let env = [("PATH".to_owned(), path)];
    let identity = || {
        let options = StartOptions {
            cache: Some(cache.path()),
            env: &env,
        };
        let plugin = RpcPlugin::connect(&found, fake.path(), T, &options).unwrap();
        plugin.languages()[0].identity()
    };

    let kept = identity();
    assert_eq!(identity(), kept);
    assert_eq!(fake.environments().len(), 1, "the answer is kept");
    install(&first);

    assert_ne!(identity(), kept);
    assert_eq!(fake.environments().len(), 2, "the plugin was asked again");
}
