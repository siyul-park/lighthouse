//! Attributes on the graph: each is a query of (attribute, file) that gives the
//! value of every node of its subject in the file, memoized by the graph and
//! read by checks like a fact. An attribute has its own read class: its facts
//! are made for what its own block reads, whichever decision reads it.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::Instant,
};

use cel::{Program, common::value::Val};
use lighthouse_graph::{Durability, Error, Graph, Input, Query, VERSION};
use lighthouse_model::{
    Options,
    ucm::{File, Held, Model, View},
};
use lighthouse_plugin::{Queries, Reads, Runtime, Text};
use lighthouse_protocol::hash;
use lighthouse_spec::{Attribute, AttributeRef, AttributeSubject, AttributeValue, Catalog};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Composition,
    builder::{Builder, Over},
    eval::{Var, cel_fact, compile, to_json},
    fact::{FUNCTION, Fact, Facts, SYMBOL, TEST, class_of},
    glob::slashed,
    graph::{Pull, Pulls, READS, SUBJECT, workspace},
    indexes::Queried,
    library::{self, FileScope, NodeScope, Role, Variables},
    views::Request,
};

/// The kind a [`Queries`] answers an attribute by.
pub const KIND: &str = "attribute";

/// What the project configures of the params of an attribute at a file, by
/// `<id>\0<file>`: as the engine resolved them there. Set for every file a
/// reader judges; a value asked without them is an error.
pub static ATTRIBUTE_PARAMS: Input<String, Options> = Input::new("attribute-params");
/// What the values of an attribute depend on besides the code and the params:
/// all its blocks and what the attribute means in each language, by id. It is
/// read before the language of a file is looked at, so adding a block for a
/// language that had none values the attribute again there. `Stable`, set from
/// the compiled attributes.
pub static ATTRIBUTE_REVISION: Input<String, String> = Input::new("attribute-revision");
/// The values of an attribute at the nodes of its subject in a file. Kept like
/// any query: a value computed under an unchanged revision, params and facts
/// is the one the next process finds.
pub static ATTRIBUTE: Query<(String, String), Evaluated> = Query::new("attribute", evaluate);

/// The values of the attributes a rule reads: field, subject and values.
pub(crate) type Values = Vec<(String, AttributeSubject, Arc<Evaluated>)>;

/// The attributes of a catalog, compiled: what the queries of a graph evaluate.
/// Made once for a catalog, with the composition its checks are made in.
pub(crate) struct Attributes {
    compiled: BTreeMap<String, Arc<Compiled>>,
}

impl Attributes {
    /// Compiles every attribute of `catalog`.
    pub(crate) fn new(comp: &Composition, catalog: &Catalog) -> Result<Self, crate::Error> {
        let mut compiled = BTreeMap::new();
        for attribute in catalog.attributes() {
            compiled.insert(
                attribute.id().to_owned(),
                Arc::new(Compiled::new(comp, attribute)?),
            );
        }
        Ok(Self { compiled })
    }

    /// Tells `graph` what each block of the attributes reads.
    pub(crate) fn declare(&self, graph: &mut Graph) -> Result<(), Error> {
        ATTRIBUTE.register(graph)?;
        for (id, attribute) in &self.compiled {
            for (_, block) in attribute.blocks() {
                graph.set_input(
                    &READS,
                    &block.class(),
                    block.reads.clone(),
                    Durability::Stable,
                )?;
            }
            graph.set_input(
                &ATTRIBUTE_REVISION,
                id,
                attribute.revision.clone(),
                Durability::Stable,
            )?;
        }
        Ok(())
    }

    fn get(&self, id: &str) -> Option<&Compiled> {
        self.compiled.get(id).map(Arc::as_ref)
    }
}

/// An attribute with every block compiled.
pub(crate) struct Compiled {
    attribute: Attribute,
    /// What the values depend on in every language: the revisions of the
    /// blocks, by the language each is declared for.
    revision: String,
    default: Option<Block>,
    languages: BTreeMap<String, Block>,
}

impl Compiled {
    fn new(comp: &Composition, attribute: &Attribute) -> Result<Self, crate::Error> {
        let id = attribute.id();
        let fields: BTreeSet<String> = attribute.refs().iter().map(|r| r.field.clone()).collect();
        let compile = |language: &str, value: &AttributeValue| {
            Block::compile(
                comp,
                id,
                &attribute.revision_in(language),
                value,
                fields.clone(),
            )
        };
        let default = attribute
            .value
            .as_ref()
            .map(|value| compile("", value))
            .transpose()?;
        let languages = attribute
            .languages
            .iter()
            .filter_map(|(language, spec)| spec.value.as_ref().map(|v| (language, v)))
            .map(|(language, value)| Ok((language.clone(), compile(language, value)?)))
            .collect::<Result<_, crate::Error>>()?;
        let mut compiled = Self {
            attribute: attribute.clone(),
            revision: String::new(),
            default,
            languages,
        };
        let revisions: Vec<(&str, &str)> = compiled
            .blocks()
            .map(|(language, block)| (language, block.revision.as_str()))
            .collect();
        compiled.revision = serde_json::to_vec(&revisions)
            .map(hash::sha256)
            .map_err(|e| crate::Error::invalid(id, format!("it cannot be hashed: {e}")))?;
        Ok(compiled)
    }

    /// The block that computes the attribute in `language`, with the language
    /// it is declared for: empty for the default.
    fn block(&self, language: &str) -> Option<(&str, &Block)> {
        match self.languages.get_key_value(language) {
            Some((own, block)) => Some((own, block)),
            None => self.default.as_ref().map(|block| ("", block)),
        }
    }

    fn blocks(&self) -> impl Iterator<Item = (&str, &Block)> {
        self.default
            .iter()
            .map(|block| ("", block))
            .chain(self.languages.iter().map(|(l, block)| (l.as_str(), block)))
    }
}

/// One computing block, compiled.
pub(crate) struct Block {
    variables: Variables,
    expression: Program,
    reads: Reads,
    /// What the values depend on besides the facts and the params.
    revision: String,
}

impl Block {
    /// `(id, content)` of the attribute: the content is what its value in the
    /// block's language depends on, besides the libraries the block calls.
    fn compile(
        comp: &Composition,
        id: &str,
        content: &Value,
        value: &AttributeValue,
        fields: BTreeSet<String>,
    ) -> Result<Self, crate::Error> {
        let block = value.cel();
        let expression = compile(comp.cel(), id, "expression", &block.expression)?;
        let variables = library::variables(
            comp,
            id,
            &block.variables,
            &[&expression],
            Role::Attribute,
            fields,
        )?;
        let mut libraries = variables.libraries.clone();
        library::with_macros(comp, &block.expression, &mut libraries);
        for variable in &block.variables {
            library::with_macros(comp, &variable.expression, &mut libraries);
        }
        let revision = serde_json::to_vec(&(&libraries, content))
            .map(hash::sha256)
            .map_err(|e| crate::Error::invalid(id, format!("it cannot be hashed: {e}")))?;
        Ok(Self {
            reads: variables.needs.reads(),
            variables,
            expression,
            revision,
        })
    }

    fn class(&self) -> String {
        class_of(&self.reads)
    }

    /// The value of the node `node`, or why there is none.
    fn value(&self, file: &FileScope<'_>, node: &dyn Val) -> Result<Value, String> {
        let node = NodeScope::new(file, Some(node));
        let mut scope = self.variables.library.new_inner_scope();
        scope.set_variable_resolver(&node);
        let value = self.expression.execute(&scope);
        if let Some(message) = file.failure() {
            return Err(message.to_owned());
        }
        value.map(|v| to_json(&v)).map_err(|e| e.to_string())
    }
}

/// The values of an attribute in one file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Evaluated {
    /// The attribute has no block for the file's language: its readers are not
    /// applicable there.
    NotApplicable,
    /// The code of the attribute failed there.
    Failed(String),
    /// The value of every node of its subject, by node id (the empty id for a
    /// file).
    Valued(BTreeMap<String, Fact>),
}

/// Why the values of an attribute in a file were not found.
enum Stop {
    /// The code of the attribute failed there: the failure is the value, which
    /// is kept, for the same code fails again.
    Failed(String),
    /// It outlasted its deadline: not kept, for a run with more time may
    /// find it.
    Late(String),
    /// The graph could not answer a query it was asked.
    Graph(Error),
}

impl Stop {
    /// Something the query is run with is missing: not the attribute's fault,
    /// so no value, and not kept.
    fn unprovided(what: impl Into<String>) -> Self {
        Self::Graph(Error::Unprovided(what.into()))
    }

    /// The code or the configuration could not be read now: not kept, for a
    /// later run may read it.
    fn incomplete(message: impl Into<String>) -> Self {
        Self::Graph(Error::Incomplete(message.into()))
    }
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Graph(error)
    }
}

/// The key of the values of attribute `id` in `file`, spelled the same wherever
/// it is asked.
pub fn key(id: &str, file: &Path) -> String {
    format!("{id}\0{}", slashed(file))
}

/// Sets what the project configures of the params of `id` at `file`.
pub fn set_params(graph: &mut Graph, id: &str, file: &Path, params: Options) -> Result<(), Error> {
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
    file: &Path,
) -> Result<Arc<Evaluated>, lighthouse_plugin::Error> {
    queries
        .pull(KIND, &key(id, file))?
        .downcast::<Evaluated>()
        .map_err(|_| lighthouse_plugin::Error::Failed(format!("`{KIND}` has an unexpected value")))
}

/// The values of the attributes `reads` in `file`; none when one of them has no
/// value for the file's language, where the reader is not applicable. An
/// attribute that failed makes the read incomplete.
pub(crate) fn read(
    queries: &dyn Queries,
    reads: &[AttributeRef],
    file: &Path,
) -> Result<Option<Values>, lighthouse_plugin::Error> {
    let mut found = Vec::new();
    for read in reads {
        let values = pull(queries, &read.id, file)?;
        match values.as_ref() {
            Evaluated::NotApplicable => return Ok(None),
            Evaluated::Failed(error) => {
                return Err(lighthouse_plugin::Error::Incomplete(format!(
                    "execution error: {error}"
                )));
            }
            Evaluated::Valued(_) => found.push((read.field.clone(), read.subject, values)),
        }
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

/// The node `id` as `value` has it, with the values of the attributes of
/// `deps` that are its fields.
pub(crate) fn attributed(value: &Value, deps: &Values, id: &str) -> Var {
    let mut value = value.clone();
    inject(&mut value, deps, Some(id));
    cel_fact(&value)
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
        let Evaluated::Valued(values) = values.as_ref() else {
            continue;
        };
        if let Some(fact) = at.and_then(|at| values.get(at)) {
            map.insert(field.clone(), fact.json());
        }
    }
}

/// The values of attribute `id` in `file`, counted as asked for.
pub(crate) fn pulled(graph: &Graph, id: &str, file: &str) -> Result<Arc<Evaluated>, Error> {
    Runtime::of(graph)?.count_attribute(id, |counter| counter.pulls += 1);
    graph.query(&ATTRIBUTE, &(id.to_owned(), file.to_owned()))
}

fn evaluate(graph: &Graph, (id, file): &(String, String)) -> Result<Evaluated, Error> {
    graph.input(&VERSION, &"binary".to_owned())?;
    let runtime = Runtime::of(graph)?;
    let started = Instant::now();
    let mut nodes = 0;
    let found = run(graph, id, file, started, &mut nodes);
    runtime.count_attribute(id, |counter| {
        counter.evaluations += 1;
        counter.nodes += nodes;
        counter.spent += started.elapsed();
    });
    let named = |message: String| format!("attribute `{id}` in `{file}`: {message}");
    match found {
        Ok(found) => Ok(found),
        Err(Stop::Failed(message)) => Ok(Evaluated::Failed(named(message))),
        Err(Stop::Late(message)) => Err(Error::Incomplete(named(message))),
        Err(Stop::Graph(error)) => Err(error),
    }
}

fn run(
    graph: &Graph,
    id: &str,
    file: &str,
    started: Instant,
    nodes: &mut usize,
) -> Result<Evaluated, Stop> {
    // Read before anything can return: whatever is found, it is found under
    // this revision.
    let revision = graph.input(&ATTRIBUTE_REVISION, &id.to_owned())?;
    let attribute = attributes_of(graph)?
        .get(id)
        .ok_or_else(|| Stop::unprovided(format!("attribute `{id}`")))?;
    if revision.as_deref() != Some(&attribute.revision) {
        return Err(Stop::unprovided(format!("the revision of `{id}`")));
    }
    let path = std::path::Path::new(file);
    let configured = graph
        .input(&ATTRIBUTE_PARAMS, &key(id, path))?
        .ok_or_else(|| Stop::unprovided(format!("the params of `{id}` in `{file}`")))?;
    let ws = workspace(graph)?;
    let held = Held::default();
    let view = View::new(graph, &held)?;
    let language = view
        .file(path)
        .ok_or_else(|| Stop::unprovided(format!("`{file}` in the model")))?
        .analysis_language()
        .to_owned();
    let Some((_, block)) = attribute.block(&language) else {
        return Ok(Evaluated::NotApplicable);
    };
    let params = attribute
        .attribute
        .resolve_params(&configured, Some(&language))
        .map_err(|e| Stop::incomplete(format!("its params do not resolve: {e}")))?;
    let mut deps = Vec::new();
    for dep in attribute.attribute.refs() {
        let values = pulled(graph, &dep.id, file)?;
        match values.as_ref() {
            // What it reads has no value in this language: nor has it.
            Evaluated::NotApplicable => return Ok(Evaluated::NotApplicable),
            Evaluated::Failed(error) => return Err(Stop::Failed(error.clone())),
            Evaluated::Valued(_) => deps.push((dep.field.clone(), dep.subject, values)),
        }
    }
    let pull = Pull::new(graph);
    let indexes = Queried::new(&pull);
    let over = Over {
        model: &view,
        indexes: &indexes,
        ws: &ws,
    };
    let request_file = if block.variables.needs.request_file()
        || attribute.attribute.subject == AttributeSubject::File
    {
        Some(file_value(graph, over, block, path, &language, &deps)?)
    } else {
        None
    };
    let request = Request::new(id, "", &language);
    if let Some(file) = &request_file {
        request.set_file(file.clone_as_boxed());
    }
    let common = FileScope::new(
        &block.variables,
        cel_fact(&Value::Object(params)),
        request,
        block.variables.held(true),
    );
    let mut values = BTreeMap::new();
    let limit = Runtime::of(graph)?.attribute_deadline();
    let mut judge = |node: &dyn Val, key: String| -> Result<(), Stop> {
        let late = || Stop::Late(format!("it took more than {}s", limit.as_secs_f64()));
        if started.elapsed() > limit {
            return Err(late());
        }
        let result = block.value(&common, node).map_err(Stop::Failed)?;
        *nodes += 1;
        values.insert(key, Fact::from(&result));
        if started.elapsed() > limit {
            return Err(late());
        }
        Ok(())
    };
    match attribute.attribute.subject {
        AttributeSubject::File => {
            let value = request_file
                .as_ref()
                .ok_or_else(|| Stop::unprovided(format!("`{file}` as a value")))?;
            judge(value.as_ref(), String::new())?;
        }
        subject => {
            let sort = match subject {
                AttributeSubject::Function => FUNCTION,
                AttributeSubject::Test => TEST,
                AttributeSubject::Symbol => SYMBOL,
                other => {
                    return Err(Stop::unprovided(format!(
                        "`{}` attributes are not evaluated yet",
                        other.name()
                    )));
                }
            };
            let facts: Arc<Facts> =
                graph.query(&SUBJECT, &(sort.to_owned(), block.class(), file.to_owned()))?;
            for (place, id) in facts.ids().enumerate() {
                let Some(built) = facts.at(place) else {
                    continue;
                };
                let own: Var;
                let held: &dyn Val = match built.fact() {
                    Some(fact) if !deps.is_empty() => {
                        own = attributed(&fact.json(), &deps, id);
                        own.as_ref()
                    }
                    Some(_) => built
                        .val()
                        .ok_or_else(|| Stop::unprovided(format!("the value of `{id}`")))?,
                    None => continue,
                };
                judge(held, id.to_owned())?;
            }
        }
    }
    Ok(Evaluated::Valued(values))
}

/// The compiled attributes of the registry `graph` runs.
fn attributes_of(graph: &Graph) -> Result<&Attributes, Error> {
    Runtime::of(graph)?
        .registry()
        .pulling()
        .and_then(|pulling| pulling.as_any().downcast_ref::<Pulls>())
        .map(Pulls::attributes)
        .ok_or_else(|| Error::Unprovided("the compiled attributes of the registry".to_owned()))
}

/// The file as an expression sees it, with the values of the attributes of
/// files it reads.
fn file_value(
    graph: &Graph,
    over: Over<'_>,
    block: &Block,
    path: &Path,
    language: &str,
    deps: &[(String, AttributeSubject, Arc<Evaluated>)],
) -> Result<Var, Stop> {
    let file: &File = over
        .model
        .file(path)
        .ok_or_else(|| Stop::unprovided(format!("`{}` in the model", path.display())))?;
    let text = lighthouse_spec::text(graph, &path.to_string_lossy())?
        .ok_or_else(|| Stop::unprovided(format!("the text of `{}`", path.display())))?;
    let text = Text::lazy(|| Ok(Arc::new(Some(text.clone()))));
    let builder = Builder::over(over, &block.variables.needs, language);
    let mut value = builder.file(file, &text);
    // What the providers could not say now is no value of the attribute.
    if let Some(error) = builder.failure() {
        return Err(Stop::incomplete(error.to_string()));
    }
    inject_file(&mut value, deps);
    Ok(cel_fact(&value))
}

#[cfg(test)]
mod tests;
