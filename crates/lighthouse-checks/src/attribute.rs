//! Attributes on the graph: each is a query of (attribute, file) that gives the
//! value of every node of its subject in the file, memoized by the graph and
//! read by checks like a fact. An attribute has its own read class: its facts
//! are made for what its own block reads, whichever decision reads it.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

use cel::{
    ExecutionError, Program,
    common::value::{CowVal, Val},
    context::VariableResolver,
};
use lighthouse_graph::{Durability, Error, Graph, Input, Query, VERSION};
use lighthouse_model::{
    Options,
    ucm::{File, Held, Model, View},
};
use lighthouse_plugin::{AttributeDef, Queries, Reads, Text, Workspace};
use lighthouse_spec::{
    Attribute, AttributeRef, AttributeSubject, AttributeValue, OBJECT, PARAMS, REQUEST, VARIABLES,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::{
    Composition,
    builder::{Builder, Over},
    cel_rule::file_level,
    eval::{Var, cel_fact, compile, compile_shared, to_json},
    fact::{FUNCTION, Fact, Facts, SYMBOL, TEST, class_of},
    graph::{Pull, READS, SUBJECT, workspace},
    indexes::Queried,
    library::{self, Needs},
    views::{Fields, Request, View as Fieldview},
};

/// The kind a [`Queries`] answers an attribute by.
pub const KIND: &str = "attribute";

/// The attributes of the run, by id. `Stable`.
pub static ATTRIBUTES: Input<String, AttributeDef> = Input::new("attribute-def");
/// What the project configures of the params of an attribute at a file, by
/// `<id>\0<file>`: as the engine resolved them there.
pub static ATTRIBUTE_PARAMS: Input<String, Options> = Input::new("attribute-params");
/// The values of an attribute at the nodes of its subject in a file.
pub static ATTRIBUTE: Query<(String, String), Evaluated> =
    Query::new("attribute", evaluate).transient();
static COUNTERS: Mutex<BTreeMap<String, Counter>> = Mutex::new(BTreeMap::new());
/// The composition attributes compile in; the one the first graph set.
static COMPOSITION: OnceLock<Composition> = OnceLock::new();
static COMPILED: Cache = Mutex::new(BTreeMap::new());

/// The values of the attributes a rule reads: field, subject and values.
pub(crate) type Values = Vec<(String, AttributeSubject, Arc<Evaluated>)>;

#[derive(Clone, Copy)]
struct NodeVariables<'s, 'a>(&'s Node<'a>);

impl Fields for NodeVariables<'_, '_> {
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        self.0.variable(name)
    }
}

/// One node being valued: the roots an expression reads.
struct Node<'a> {
    block: &'a Block,
    object: &'a dyn Val,
    params: Var,
    request: Request,
    values: Vec<OnceLock<Option<Var>>>,
    failed: OnceLock<String>,
}

impl<'a> Node<'a> {
    fn new(
        block: &'a Block,
        object: &'a dyn Val,
        params: &Map<String, Value>,
        language: &str,
        id: &str,
        file: Option<&Var>,
    ) -> Self {
        let request = Request::new(id, "", language);
        if let Some(file) = file {
            request.set_file(file.clone_as_boxed());
        }
        Self {
            block,
            object,
            params: cel_fact(&Value::Object(params.clone())),
            request,
            values: block.variables.iter().map(|_| OnceLock::new()).collect(),
            failed: OnceLock::new(),
        }
    }

    fn value(&self) -> Result<Value, String> {
        let mut scope = self.block.library.new_inner_scope();
        scope.set_variable_resolver(self);
        let value = self.block.expression.execute(&scope);
        if let Some(message) = self.failed.get() {
            return Err(message.clone());
        }
        value.map(|v| to_json(&v)).map_err(|e| e.to_string())
    }

    fn variable(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        let at = self
            .block
            .variables
            .iter()
            .position(|(variable, _)| variable == name)
            .filter(|at| self.block.used[*at])
            .ok_or_else(|| ExecutionError::no_such_key(name))?;
        self.values[at]
            .get_or_init(|| self.compute(at))
            .as_ref()
            .map(|v| v.as_ref())
            .ok_or_else(|| ExecutionError::undeclared_reference(name))
    }

    fn compute(&self, at: usize) -> Option<Var> {
        let (name, program) = &self.block.variables[at];
        let mut scope = self.block.library.new_inner_scope();
        scope.set_variable_resolver(self);
        let made = program
            .execute(&scope)
            .map_err(|e| format!("variable `{name}`: {e}"))
            .and_then(|v| {
                Var::try_from(v).map_err(|_| format!("variable `{name}`: the value cannot be held"))
            });
        match made {
            Ok(var) => Some(var),
            Err(message) => {
                let _ = self.failed.set(message);
                None
            }
        }
    }
}

impl VariableResolver for Node<'_> {
    fn resolve<'b>(&'b self, variable: &str) -> Option<CowVal<'b, 'b>> {
        match variable {
            OBJECT => Some(CowVal::Borrowed(self.object)),
            PARAMS => Some(CowVal::Borrowed(self.params.as_ref())),
            REQUEST => Some(CowVal::Borrowed(&self.request)),
            VARIABLES => Some(CowVal::owned(Fieldview(NodeVariables(self)))),
            _ => None,
        }
    }
}

type Cache = Mutex<BTreeMap<String, Arc<Compiled>>>;

/// An attribute with every block compiled.
pub(crate) struct Compiled {
    attribute: Attribute,
    default: Option<Block>,
    languages: BTreeMap<String, Block>,
    direct: Vec<(String, String, AttributeSubject)>,
}

impl Compiled {
    fn block(&self, language: &str) -> Option<&Block> {
        self.languages.get(language).or(self.default.as_ref())
    }

    fn blocks(&self) -> impl Iterator<Item = &Block> {
        self.default.iter().chain(self.languages.values())
    }
}

/// One computing block, compiled.
pub(crate) struct Block {
    library: cel::Context<'static, 'static>,
    variables: Vec<(String, Arc<Program>)>,
    used: Vec<bool>,
    expression: Program,
    reads: Reads,
    needs: Needs,
}

impl Block {
    fn compile(
        comp: &Composition,
        id: &str,
        value: &AttributeValue,
        fields: std::collections::BTreeSet<String>,
    ) -> Result<Self, crate::Error> {
        let cel = comp.cel();
        let block = value.cel();
        let mut library = cel.context();
        let declared = library::declare_variables(cel, id, &mut library, &block.variables)?;
        let variables: Vec<(String, Arc<Program>)> = declared
            .values
            .iter()
            .map(|v| {
                Ok((
                    v.name.clone(),
                    compile_shared(cel, id, &format!("variable `{}`", v.name), &v.expression)?,
                ))
            })
            .collect::<Result<_, crate::Error>>()?;
        let level = file_level(&variables);
        let shared = |name: &str| {
            variables
                .iter()
                .zip(&level)
                .any(|((variable, _), level)| *level && variable == name)
        };
        library::check_scope(cel, id, &declared.functions, &declared.bodies, &shared)?;
        let expression = compile(cel, id, "expression", &block.expression)?;
        let read: Vec<&Program> = variables
            .iter()
            .map(|(_, p)| p.as_ref())
            .chain(declared.bodies.iter().map(Arc::as_ref))
            .chain([&expression])
            .collect();
        library::check_calls(
            comp,
            id,
            &library,
            &declared.functions,
            read.iter().copied(),
        )?;
        let names: Vec<&str> = variables.iter().map(|(n, _)| n.as_str()).collect();
        library::check_roots(id, &names, read.iter().copied(), false)?;
        let (used, called) = library::reached(
            &variables,
            &declared.functions,
            &declared.bodies,
            &[&expression],
        );
        let needs = Needs::reading_attributed(
            library::read_by(&[&expression], &variables, &used, &declared.bodies, &called),
            fields,
        );
        Ok(Self {
            reads: needs.reads(),
            needs,
            library,
            variables,
            used,
            expression,
        })
    }

    fn class(&self) -> String {
        class_of(&self.reads)
    }
}

/// The values of an attribute in one file: by node id (the empty id for a
/// file), or why they could not be found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Evaluated {
    /// Whether the attribute has a block for the file's language; without one
    /// the readers are not applicable there.
    pub applicable: bool,
    pub values: BTreeMap<String, Fact>,
    pub error: Option<String>,
}

/// What evaluations of one attribute cost, for `--timings`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Counter {
    pub evaluations: usize,
    pub nodes: usize,
    pub seconds: f64,
}

/// The key of the values of attribute `id` in `file`.
pub fn key(id: &str, file: &str) -> String {
    format!("{id}\0{file}")
}

/// What each attribute has cost so far in this process.
pub fn counters() -> BTreeMap<String, Counter> {
    COUNTERS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

/// Declares the attributes of the run to `graph`: their definitions, and the
/// read class of each block.
pub(crate) fn declare(graph: &mut Graph, comp: &Composition, ws: &Workspace) -> Result<(), Error> {
    let _ = COMPOSITION.set(comp.clone());
    ATTRIBUTE.register(graph)?;
    let all: BTreeMap<String, AttributeDef> = ws
        .attributes
        .iter()
        .filter_map(|d| {
            let id = d.document["metadata"]["name"].as_str()?.to_owned();
            Some((id, d.clone()))
        })
        .collect();
    for (id, def) in &all {
        graph.set_input(&ATTRIBUTES, id, def.clone(), Durability::Stable)?;
        let made = compiled(def, &all).map_err(|e| Error::Encode(format!("{id}: {e}")))?;
        for block in made.blocks() {
            graph.set_input(
                &READS,
                &block.class(),
                block.reads.clone(),
                Durability::Stable,
            )?;
        }
    }
    Ok(())
}

/// Sets what the project configures of the params of `id` at `file`.
pub fn set_params(graph: &mut Graph, id: &str, file: &str, params: Options) -> Result<(), Error> {
    graph.set_input(
        &ATTRIBUTE_PARAMS,
        &key(id, file),
        params,
        Durability::Volatile,
    )
}

/// The values of attribute `id` in `file`, as the graph holds them.
pub(crate) fn pull(
    queries: &dyn Queries,
    id: &str,
    file: &str,
) -> Result<Arc<Evaluated>, lighthouse_plugin::Error> {
    queries
        .pull(KIND, &key(id, file))?
        .downcast::<Evaluated>()
        .map_err(|_| lighthouse_plugin::Error::Failed(format!("`{KIND}` has an unexpected value")))
}

/// The values of the attributes `reads` in `file`; none when one of them has no
/// value for the file's language, where the reader is not applicable. An
/// attribute that failed makes the read incomplete, naming `rule`.
pub(crate) fn read(
    queries: &dyn Queries,
    reads: &[AttributeRef],
    file: &str,
    rule: &str,
) -> Result<Option<Values>, lighthouse_plugin::Error> {
    let mut found = Vec::new();
    for read in reads {
        let values = pull(queries, &read.id, file)?;
        if let Some(error) = &values.error {
            return Err(lighthouse_plugin::Error::Incomplete(format!(
                "{rule}: execution error: {error}"
            )));
        }
        if !values.applicable {
            return Ok(None);
        }
        found.push((read.field.clone(), read.subject, values));
    }
    Ok(Some(found))
}

/// Puts the values of the attributes of `deps` into `value`: those of a file
/// into the file, those of symbols into the elements of its `symbols`.
pub(crate) fn inject_file(value: &mut Value, deps: &[(String, AttributeSubject, Arc<Evaluated>)]) {
    inject(value, deps, None);
    if let Some(symbols) = value.get_mut("symbols").and_then(Value::as_array_mut) {
        for symbol in symbols {
            let id = symbol.get("id").and_then(Value::as_str).map(str::to_owned);
            inject(symbol, deps, id.as_deref());
        }
    }
}

/// Puts the values of the attributes of `deps` that are fields of the node
/// `id` (the file when `None`) into `value`.
pub(crate) fn inject(
    value: &mut Value,
    deps: &[(String, AttributeSubject, Arc<Evaluated>)],
    id: Option<&str>,
) {
    let Some(map) = value.as_object_mut() else {
        return;
    };
    for (field, subject, values) in deps {
        let at = match (subject, id) {
            (AttributeSubject::File, None) => Some(""),
            (AttributeSubject::File, Some(_)) | (_, None) => None,
            (_, Some(id)) => Some(id),
        };
        if let Some(fact) = at.and_then(|at| values.values.get(at)) {
            map.insert(field.clone(), fact.json());
        }
    }
}

fn evaluate(graph: &Graph, (id, file): &(String, String)) -> Result<Evaluated, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let started = Instant::now();
    let mut nodes = 0;
    let found = run(graph, id, file, started, &mut nodes);
    let mut counters = COUNTERS.lock().unwrap_or_else(PoisonError::into_inner);
    let counter = counters.entry(id.clone()).or_default();
    counter.evaluations += 1;
    counter.nodes += nodes;
    counter.seconds += started.elapsed().as_secs_f64();
    drop(counters);
    Ok(match found {
        Ok(found) => found,
        Err(message) => Evaluated {
            applicable: true,
            error: Some(format!("attribute `{id}` in `{file}`: {message}")),
            ..Evaluated::default()
        },
    })
}

fn run(
    graph: &Graph,
    id: &str,
    file: &str,
    started: Instant,
    nodes: &mut usize,
) -> Result<Evaluated, String> {
    let broken = |e: Error| e.to_string();
    let def = graph
        .input(&ATTRIBUTES, &id.to_owned())
        .map_err(broken)?
        .ok_or("it is not declared")?;
    let all = BTreeMap::new();
    let attribute = compiled(&def, &all).or_else(|_| {
        // Dependencies are compiled with the definitions of the run.
        let all = definitions(graph, &def).map_err(|e| e.to_string())?;
        compiled(&def, &all)
    })?;
    let configured = graph
        .input(&ATTRIBUTE_PARAMS, &key(id, file))
        .map_err(broken)?
        .map(|p| p.as_ref().clone())
        .unwrap_or_default();
    let ws = workspace(graph).map_err(broken)?;
    let held = Held::default();
    let view = View::new(graph, &held).map_err(broken)?;
    let language = view
        .file(std::path::Path::new(file))
        .map_or("", |f| f.analysis_language())
        .to_owned();
    let Some(block) = attribute.block(&language) else {
        return Ok(Evaluated::default());
    };
    let params = attribute
        .attribute
        .resolve_params(&configured, Some(&language))
        .map_err(|e| e.to_string())?;
    let mut deps = Vec::new();
    for (dep, field, subject) in &attribute.direct {
        let values = graph
            .query(&ATTRIBUTE, &(dep.clone(), file.to_owned()))
            .map_err(broken)?;
        if let Some(error) = &values.error {
            return Err(error.clone());
        }
        deps.push((field.clone(), *subject, values));
    }
    let pull = Pull::new(graph);
    let indexes = Queried::new(&pull);
    let over = Over {
        model: &view,
        indexes: &indexes,
        ws: &ws,
    };
    let path = std::path::Path::new(file);
    let request_file =
        if block.needs.request_file() || attribute.attribute.subject == AttributeSubject::File {
            Some(file_value(graph, over, block, path, &language, &deps)?)
        } else {
            None
        };
    let mut values = BTreeMap::new();
    let limit = deadline();
    let mut judge = |node: &dyn Val, key: String| -> Result<(), String> {
        if started.elapsed() > limit {
            return Err(format!("it took more than {}s", limit.as_secs_f64()));
        }
        let result =
            Node::new(block, node, &params, &language, id, request_file.as_ref()).value()?;
        *nodes += 1;
        values.insert(key, Fact::from(&result));
        Ok(())
    };
    match attribute.attribute.subject {
        AttributeSubject::File => {
            let value = request_file.as_ref().ok_or("it has no file")?;
            judge(value.as_ref(), String::new())?;
        }
        subject => {
            let sort = match subject {
                AttributeSubject::Function => FUNCTION,
                AttributeSubject::Test => TEST,
                AttributeSubject::Symbol => SYMBOL,
                other => {
                    return Err(format!(
                        "`{}` attributes are not evaluated yet",
                        other.name()
                    ));
                }
            };
            let facts: Arc<Facts> = graph
                .query(&SUBJECT, &(sort.to_owned(), block.class(), file.to_owned()))
                .map_err(broken)?;
            for (place, id) in facts.ids().enumerate() {
                let Some(built) = facts.at(place) else {
                    continue;
                };
                let own: Var;
                let held: &dyn Val = match built.fact_ref() {
                    Some(fact) if !deps.is_empty() => {
                        let mut json = fact.json();
                        inject(&mut json, &deps, Some(id));
                        own = cel_fact(&json);
                        own.as_ref()
                    }
                    Some(_) => built.val().ok_or("a node has no value")?,
                    None => continue,
                };
                judge(held, id.to_owned())?;
            }
        }
    }
    Ok(Evaluated {
        applicable: true,
        values,
        error: None,
    })
}

fn deadline() -> Duration {
    std::env::var("LIGHTHOUSE_ATTRIBUTE_DEADLINE")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .map_or(Duration::from_secs(10), Duration::from_secs_f64)
}

/// The definitions of the attribute and of what it reads.
fn definitions(graph: &Graph, def: &AttributeDef) -> Result<BTreeMap<String, AttributeDef>, Error> {
    let mut all = BTreeMap::new();
    let mut pending: Vec<String> = def.direct.clone();
    while let Some(id) = pending.pop() {
        if all.contains_key(&id) {
            continue;
        }
        if let Some(found) = graph.input(&ATTRIBUTES, &id)? {
            pending.extend(found.direct.iter().cloned());
            all.insert(id, found.as_ref().clone());
        }
    }
    Ok(all)
}

/// The file as an expression sees it, with the values of the attributes of
/// files it reads.
fn file_value(
    graph: &Graph,
    over: Over<'_>,
    block: &Block,
    path: &std::path::Path,
    language: &str,
    deps: &[(String, AttributeSubject, Arc<Evaluated>)],
) -> Result<Var, String> {
    let file: &File = over
        .model
        .file(path)
        .ok_or("the file is not in the model")?;
    let text = lighthouse_spec::text(graph, &path.to_string_lossy())
        .map_err(|e| e.to_string())?
        .unwrap_or_default();
    let text = Text::lazy(|| Ok(Arc::new(Some(text.clone()))));
    let builder = Builder::over(over, &block.needs, language);
    let mut value = builder.file(file, &text);
    if let Some(error) = builder.failure() {
        return Err(error.to_string());
    }
    inject_file(&mut value, deps);
    Ok(cel_fact(&value))
}

/// The compiled attribute of `def`, made once for each wording of it.
fn compiled(
    def: &AttributeDef,
    all: &BTreeMap<String, AttributeDef>,
) -> Result<Arc<Compiled>, String> {
    let comp = COMPOSITION
        .get()
        .ok_or_else(|| "attributes are evaluated before any was declared".to_owned())?;
    let key = serde_json::to_string(&(&def.document, &def.direct)).unwrap_or_default();
    let mut cache = COMPILED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(found) = cache.get(&key) {
        return Ok(found.clone());
    }
    let made = Arc::new(compile_def(comp, def, all)?);
    cache.insert(key, made.clone());
    Ok(made)
}

fn compile_def(
    comp: &Composition,
    def: &AttributeDef,
    all: &BTreeMap<String, AttributeDef>,
) -> Result<Compiled, String> {
    let attribute: Attribute = serde_json::from_value(def.document.clone())
        .map_err(|e| format!("an attribute document: {e}"))?;
    let id = attribute.id().to_owned();
    let mut direct = Vec::new();
    for dep in &def.direct {
        let other: Attribute = all
            .get(dep)
            .ok_or_else(|| format!("{id}: reads `{dep}`, which is no attribute"))
            .and_then(|d| serde_json::from_value(d.document.clone()).map_err(|e| e.to_string()))?;
        direct.push((dep.clone(), other.field.clone(), other.subject));
    }
    let fields: std::collections::BTreeSet<String> = direct.iter().map(|d| d.1.clone()).collect();
    let compile = |value: &AttributeValue| {
        Block::compile(comp, &id, value, fields.clone()).map_err(|e| e.to_string())
    };
    let default = attribute.value.as_ref().map(compile).transpose()?;
    let languages = attribute
        .languages
        .iter()
        .filter_map(|(l, spec)| spec.value.as_ref().map(|v| (l, v)))
        .map(|(l, v)| Ok((l.clone(), compile(v)?)))
        .collect::<Result<_, String>>()?;
    Ok(Compiled {
        attribute,
        default,
        languages,
        direct,
    })
}
