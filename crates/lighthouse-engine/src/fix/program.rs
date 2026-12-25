//! The fix a run of the program of a fix by a command makes: what it is
//! given, the text it prints and the edits that make. It is the part of the
//! fix by a command that needs neither the run nor the graph, so a node of the
//! graph (see [`super::node`]) and the fix run both call it.

use std::{
    collections::BTreeMap,
    env,
    path::{Path, PathBuf},
};

use lighthouse_model::{Diagnostic, Safety, slashed};
use lighthouse_plugin::Workspace;
use lighthouse_process::{Environment, Home, Job, Ran, context, expand};
use lighthouse_protocol::hash;
use lighthouse_spec::{
    Cwd, FixScope, Output, Point, Program, Stdin, file_attribute,
    request::{FILE, LINE, RULE, SYMBOL},
};
use serde_json::json;

use super::{
    edits::{TextEdit, replace_changed},
    model::choose_extent,
    node::Made,
    rewrite::{Base, Bounds, Change, Changes, accept},
};

/// How many characters of what a program said a reason carries.
const SAID_SHOWN: usize = 400;

/// What a file with no provider attributes has.
static NO_ATTRIBUTES: BTreeMap<String, serde_json::Value> = BTreeMap::new();

/// What a run of the program is given.
pub(super) struct Launch<'a> {
    /// The program of the language of the finding's file.
    pub(super) program: &'a Program,
    pub(super) finding: &'a Diagnostic,
    /// The text of the finding's file as it stands.
    pub(super) text: &'a str,
    /// The params the finding's rule ran with.
    pub(super) params: &'a serde_json::Map<String, serde_json::Value>,
    /// What the provider says of the finding's file, for `{{ request.file.<attribute> }}`.
    pub(super) attributes: &'a BTreeMap<String, serde_json::Value>,
}

/// The fix a command makes for `finding`: what `change` says the program
/// changed, held to `scope`, as the edits of the files of `base`.
pub(super) fn command_fix(
    (program, finding, text, params): (
        &Program,
        &Diagnostic,
        &str,
        &serde_json::Map<String, serde_json::Value>,
    ),
    (scope, description): (FixScope, &str),
    base: &dyn Base,
    change: impl FnOnce(&Launch<'_>) -> Result<Changes, String>,
) -> Result<Made, String> {
    let project = base.project();
    let changes = change(&Launch {
        program,
        finding,
        text,
        params,
        attributes: project
            .file(&finding.file)
            .map_or(&NO_ATTRIBUTES, |f| &f.attributes),
    })?;
    let extents = if scope == FixScope::Symbol {
        vec![choose_extent(project, finding, text)?]
    } else {
        Vec::new()
    };
    let bounds = Bounds {
        who: "the command",
        scope,
        file: &finding.file,
        extents: &extents,
    };
    let after = accept(changes, &bounds, base).map_err(|(_, why)| why)?;
    let (edits, bases) = edits_of(&after, base)?;
    Ok(Made {
        description: description.to_owned(),
        safety: Safety::Safe,
        edits: edits.into(),
        bases,
        moves_only: false,
        left: BTreeMap::new(),
    })
}

/// Whether the program reads the file on stdin and prints its new text.
pub(super) fn is_filter(program: &Program) -> bool {
    program.stdin == Stdin::File && program.output(Point::Fix) == Output::Stdout
}

/// The change of a filter: the program is given the file on stdin, in the
/// project, and prints its new text.
pub(super) fn filter(launch: &Launch<'_>, workspace: &Workspace) -> Result<Changes, String> {
    let ran = run(launch, workspace, &workspace.root, None)?;
    filtered(launch, ran)
}

/// One run of the program in `dir`, where it may write only `writable`.
pub(super) fn run(
    launch: &Launch<'_>,
    workspace: &Workspace,
    dir: &Path,
    writable: Option<&Path>,
) -> Result<Ran, String> {
    let (program, finding) = (launch.program, launch.finding);
    let shown = program.shown();
    if let Some(attribute) = program
        .command
        .iter()
        .filter_map(|arg| file_attribute(arg))
        .find(|attribute| !launch.attributes.contains_key(*attribute))
    {
        return Err(format!(
            "`{}` has no `{attribute}` attribute: the provider of its language states none",
            finding.file.display()
        ));
    }
    let command = expand(&program.command, dir, |arg| match arg {
        FILE if program.cwd == Cwd::File => Some(vec![
            finding
                .file
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        ]),
        FILE => Some(vec![slashed(&finding.file)]),
        LINE => Some(vec![finding.span.start.line.to_string()]),
        SYMBOL => Some(vec![finding.symbol.clone().unwrap_or_default()]),
        RULE => Some(vec![finding.rule_id.clone()]),
        _ => file_attribute(arg).and_then(|attribute| {
            launch
                .attributes
                .get(attribute)
                .map(|v| vec![lighthouse_model::ucm::text_of(v)])
        }),
    })?;
    let rule = json!({
        "rule": finding.rule_id,
        "message": finding.message,
        "file": finding.file,
        "line": finding.span.start.line,
        "symbol": finding.symbol,
        "fingerprint": finding.fingerprint.as_str(),
        "evidence": finding.evidence,
    });
    let environment = Environment::new(
        &workspace.sandbox.plugin_env,
        &program.env,
        context(
            &rule.to_string(),
            &serde_json::Value::Object(launch.params.clone()).to_string(),
        ),
        Home::User,
        |name| env::var(name).ok(),
    )?;
    let policy = program.policy(&workspace.sandbox);
    // A fix that builds (`go mod tidy`) keeps what it builds where a check does.
    let mut profile = policy.profile(&workspace.root, dir).caching();
    profile.writes.extend(writable.map(Path::to_owned));
    let stdin = match program.stdin {
        Stdin::None => &[][..],
        Stdin::File => launch.text.as_bytes(),
    };
    let at = match program.cwd {
        Cwd::File => dir.join(finding.file.parent().unwrap_or(Path::new(""))),
        Cwd::Root => dir.to_owned(),
    };
    let at = if at.is_dir() { at } else { dir.to_owned() };
    let job = Job {
        command: &command,
        dir: &at,
        stdin,
        environment: &environment,
        timeout: program.timeout(Point::Fix),
        policy: &policy,
        profile: &profile,
    };
    // A filter's stdout is the new text of a file, not something to read.
    let ran = if program.output(Point::Fix) == Output::Stdout {
        job.run_keeping_stdout()
    } else {
        job.run()
    }
    .map_err(|reason| format!("`{shown}`: {reason}"))?;
    ran.exit(&program.success(Point::Fix))
        .map_err(|reason| format!("`{shown}` {reason}"))?;
    Ok(ran)
}

/// The change of a program whose stdout is the new text of the finding's
/// file.
pub(super) fn filtered(launch: &Launch<'_>, ran: Ran) -> Result<Changes, String> {
    let new =
        std::str::from_utf8(&ran.stdout).map_err(|_| "stdout is not valid UTF-8".to_owned())?;
    if new == launch.text {
        return Err(unchanged(&ran));
    }
    if new.is_empty() {
        return Err("the command printed no text, so it changed nothing".to_owned());
    }
    Ok(Changes::from([(
        launch.finding.file.clone(),
        Change::Text(new.to_owned()),
    )]))
}

/// A run that changed nothing, with what the program said as the reason.
pub(super) fn unchanged(ran: &Ran) -> String {
    let said = String::from_utf8_lossy(&ran.stderr);
    let said: String = said.trim().chars().take(SAID_SHOWN).collect();
    if said.is_empty() {
        "the command changed no file".to_owned()
    } else {
        format!("the command changed no file: {said}")
    }
}

/// The text edits that turn each file of `after` from what stands into the
/// program's version, and the digest of each as it stands.
fn edits_of(
    after: &BTreeMap<PathBuf, String>,
    base: &dyn Base,
) -> Result<(Vec<TextEdit>, BTreeMap<PathBuf, String>), String> {
    let mut edits = Vec::new();
    let mut bases = BTreeMap::new();
    for (path, new) in after {
        let old = base
            .text(path)
            .ok_or_else(|| format!("`{}` cannot be read", path.display()))?;
        bases.insert(path.clone(), hash::sha256(&old));
        edits.extend(replace_changed(path, &old, new));
    }
    if edits.is_empty() {
        return Err("the command changed nothing".to_owned());
    }
    Ok((edits, bases))
}
