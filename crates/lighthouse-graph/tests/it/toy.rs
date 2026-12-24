//! A toy model shaped like the engine's layers: files are inputs; `parse`
//! reads one file, `api` is what other files see of it, `uses` and `deps`
//! follow its imports, `attributes` is the per-file layer and `report` the
//! whole-project aggregate.

use std::{collections::BTreeMap, path::Path};

use lighthouse_graph::{Durability, Error, Graph, Input, Options, Query, VERSION};
use serde::{Deserialize, Serialize};

pub(crate) static FILE: Input<String, Option<String>> = Input::new("file");
pub(crate) static FILES: Input<(), Vec<String>> = Input::new("files");
pub(crate) static CONFIG: Input<(), String> = Input::new("config");

pub(crate) static PARSE: Query<String, Parsed> = Query::new("parse", parse);
pub(crate) static API: Query<String, String> = Query::new("api", api);
pub(crate) static USES: Query<String, Vec<String>> = Query::new("uses", uses);
pub(crate) static DEPS: Query<String, Vec<(String, String)>> = Query::new("deps", deps);
pub(crate) static NATIVES: Query<String, Natives> = Query::new("natives", natives);
pub(crate) static REPORT: Query<(), Vec<(String, Natives)>> = Query::new("report", report);
/// The report again, fanned out over the files: it must equal `REPORT`.
pub(crate) static PAR_REPORT: Query<(), Vec<(String, Natives)>> =
    Query::new("par-report", par_report);

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(crate) struct Parsed {
    pub api: String,
    pub body: String,
    pub uses: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Natives {
    pub body: String,
    pub deps: Vec<(String, String)>,
    pub config: String,
}

/// A file is `api=<text>;body=<text>;uses=<a,b>`; a removed file parses to
/// nothing.
fn parse(graph: &Graph, path: &String) -> Result<Parsed, Error> {
    let version = graph
        .input(&VERSION, &"parser".to_owned())?
        .unwrap_or_default();
    let Some(text) = graph
        .input(&FILE, path)?
        .and_then(|file| file.as_ref().clone())
    else {
        return Ok(Parsed::default());
    };
    let mut parsed = Parsed {
        body: format!("{version}"),
        ..Parsed::default()
    };
    for part in text.split(';') {
        match part.split_once('=') {
            Some(("api", api)) => parsed.api = api.to_owned(),
            Some(("body", body)) => parsed.body.push_str(body),
            Some(("uses", uses)) => {
                parsed.uses = uses
                    .split(',')
                    .filter(|u| !u.is_empty())
                    .map(str::to_owned)
                    .collect()
            }
            _ => {}
        }
    }
    Ok(parsed)
}

fn api(graph: &Graph, path: &String) -> Result<String, Error> {
    Ok(graph.query(&PARSE, path)?.api.clone())
}

fn uses(graph: &Graph, path: &String) -> Result<Vec<String>, Error> {
    Ok(graph.query(&PARSE, path)?.uses.clone())
}

fn deps(graph: &Graph, path: &String) -> Result<Vec<(String, String)>, Error> {
    let mut deps = Vec::new();
    for used in graph.query(&USES, path)?.iter() {
        deps.push((used.clone(), graph.query(&API, used)?.as_ref().clone()));
    }
    Ok(deps)
}

fn natives(graph: &Graph, path: &String) -> Result<Natives, Error> {
    let version = graph
        .input(&VERSION, &"natives".to_owned())?
        .unwrap_or_default();
    let body = format!("{version}:{}", graph.query(&PARSE, path)?.body);
    let deps = graph.query(&DEPS, path)?.as_ref().clone();
    Ok(Natives {
        body,
        deps,
        config: graph
            .input(&CONFIG, &())?
            .map(|c| c.as_ref().clone())
            .unwrap_or_default(),
    })
}

fn report(graph: &Graph, _: &()) -> Result<Vec<(String, Natives)>, Error> {
    let mut all = Vec::new();
    for path in graph.input(&FILES, &())?.unwrap_or_default().iter() {
        all.push((path.clone(), graph.query(&NATIVES, path)?.as_ref().clone()));
    }
    Ok(all)
}

fn par_report(graph: &Graph, _: &()) -> Result<Vec<(String, Natives)>, Error> {
    let files = graph
        .input(&FILES, &())?
        .unwrap_or_default()
        .as_ref()
        .clone();
    graph
        .par_map(files, |graph, path| {
            Ok((path.clone(), graph.query(&NATIVES, path)?.as_ref().clone()))
        })
        .into_iter()
        .collect()
}

/// The inputs of a toy project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Project {
    pub files: BTreeMap<String, String>,
    pub config: String,
    pub versions: BTreeMap<String, String>,
}

impl Project {
    pub(crate) fn new() -> Self {
        let versions = [("parser", "p1"), ("natives", "f1")]
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .into();
        Self {
            files: BTreeMap::new(),
            config: "c1".into(),
            versions,
        }
    }
}

/// Opens a graph on disk, or in memory without a path, .
pub(crate) fn options(project: &Project) -> Options {
    Options {
        versions: project.versions.clone(),
        verify: 0,
        ..Options::default()
    }
}

/// Opens a graph with the project's versions and no verify mode.
pub(crate) fn open(path: Option<&Path>, project: &Project) -> Graph {
    open_with(path, options(project))
}

pub(crate) fn open_with(path: Option<&Path>, options: Options) -> Graph {
    match path {
        Some(path) => Graph::open(path, options),
        None => Graph::in_memory(options),
    }
    .expect("open")
}

/// Sets every input to the project's: `known` are the paths ever seen, so
/// that a removed file is set to nothing.
pub(crate) fn apply(graph: &mut Graph, project: &Project, known: &[String]) {
    for path in known {
        graph
            .set_input(
                &FILE,
                path,
                project.files.get(path).cloned(),
                Durability::Volatile,
            )
            .expect("set file");
    }
    let list: Vec<String> = project.files.keys().cloned().collect();
    graph
        .set_input(&FILES, &(), list, Durability::Volatile)
        .expect("set files");
    graph
        .set_input(&CONFIG, &(), project.config.clone(), Durability::Stable)
        .expect("set config");
    for (name, version) in &project.versions {
        graph
            .set_input(&VERSION, name, version.clone(), Durability::Static)
            .expect("set version");
    }
}

/// Pulls the layers from the bottom up: a stored node whose dependency is of
/// a kind this process has not used yet counts as moved, so each kind is
/// used before anything above it is validated, as the report would.
fn bottom_up(graph: &Graph) {
    let files = graph.input(&FILES, &()).expect("files").unwrap_or_default();
    for path in files.iter() {
        graph.query(&PARSE, path).expect("parse");
        for used in graph.query(&USES, path).expect("uses").iter() {
            graph.query(&API, used).expect("api");
        }
        graph.query(&DEPS, path).expect("deps");
        graph.query(&NATIVES, path).expect("natives");
    }
}

pub(crate) fn pull_par(graph: &Graph) -> Vec<(String, Natives)> {
    bottom_up(graph);
    graph
        .query(&PAR_REPORT, &())
        .expect("par report")
        .as_ref()
        .clone()
}

pub(crate) fn pull(graph: &Graph) -> Vec<(String, Natives)> {
    bottom_up(graph);
    graph.query(&REPORT, &()).expect("report").as_ref().clone()
}

/// The report from a graph that has never run.
pub(crate) fn from_scratch(project: &Project, known: &[String]) -> Vec<(String, Natives)> {
    let mut graph = open(None, project);
    apply(&mut graph, project, known);
    pull(&graph)
}

/// The path inside `kind("path")`, or empty for `report(())`.
pub(crate) fn path_of(label: &str) -> &str {
    label.split('"').nth(1).unwrap_or("")
}

pub(crate) fn kind_of(label: &str) -> &str {
    label.split('(').next().unwrap_or(label)
}

/// The paths of the files of `project`.
pub(crate) fn known(project: &Project) -> Vec<String> {
    project.files.keys().cloned().collect()
}

/// `project` with `text` as the file at `path`.
pub(crate) fn edited(project: &Project, path: &str, text: &str) -> Project {
    let mut project = project.clone();
    project.files.insert(path.to_owned(), text.to_owned());
    project
}
