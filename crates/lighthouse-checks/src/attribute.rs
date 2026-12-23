//! Attributes on the graph: each is a query of (attribute, file) that gives the
//! value of every node of its subject in the file, memoized by the graph and
//! read by checks like an attribute. An attribute has its own read class: its attributes
//! are made for what its own block reads, whichever rule reads it.

use std::{
    any::Any,
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Arc,
    time::Instant,
};

use cel::common::types::CelNull;
use cel::common::value::Val;
use lighthouse_graph::{Durability, Error, Graph, Input, Query, VERSION};
use lighthouse_model::{
    Options,
    ucm::{File, Held, Model, SymbolId, View},
};
use lighthouse_plugin::{Queries, Reads, Runtime, Text};
use lighthouse_protocol::hash;
use lighthouse_spec::{
    Attribute, AttributeParams, AttributeRef, AttributeValue, Catalog, SharedProgram, SubjectKind,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    Composition,
    builder::{Builder, Over},
    eval::{Var, cel_var, compile, to_json},
    glob::slashed,
    graph::{Pull, Pulls, READS, native, workspace},
    indexes::Queried,
    library::Needs,
    library::{self, FileScope, NodeScope, Role, Variables},
    native::{Data, Natives, Selected, class_of, subject_key},
    views::Request,
};

/// The kind a [`Queries`] answers an attribute by.
pub const KIND: &str = "attribute";

/// The configuration in force at a file of the project, by path: the key of its
/// params. Set for every file, judged or not, for a relation may lead to any.
pub static ATTRIBUTE_CONFIGURATION: Input<String, String> = Input::new("attribute-configuration");
/// The params of attributes by id, as the engine resolved them, once for each
/// distinct configuration.
pub static ATTRIBUTE_CONFIGURATIONS: Input<String, AttributeParams> =
    Input::new("attribute-configurations");
/// The params of an attribute at a file: what of the configuration there is
/// its own, so that setting another's leaves its values as they are. A file
/// without a configuration is an error.
pub static ATTRIBUTE_PARAMS: Query<(String, String), Options> =
    Query::new("attribute-params", configured);
/// What the values of an attribute depend on besides the code and the params:
/// all its blocks and what the attribute means in each language, by id. It is
/// read before the language of a file is looked at, so adding a block for a
/// language that had none values the attribute again there. `Stable`, set from
/// the compiled attributes.
pub static ATTRIBUTE_REVISION: Input<String, String> = Input::new("attribute-revision");
/// The values of an attribute at the nodes of its subject in a file. Kept like
/// any query: a value computed under an unchanged revision, params and attributes
/// is the one the next process finds.
pub static ATTRIBUTE: Query<(String, String), Evaluated> = Query::new("attribute", evaluate);

/// The values of the attributes a rule reads: field, subject and values.
pub(crate) type Values = Vec<(String, SubjectKind, Arc<Evaluated>)>;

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
        ATTRIBUTE_PARAMS.register(graph)?;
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

    /// The attributes whose field is among `fields`, as the nodes of a file
    /// are given them: those that are not fields of files.
    pub(crate) fn refs_of(&self, fields: &BTreeSet<String>) -> Vec<AttributeRef> {
        self.compiled
            .values()
            .map(|compiled| &compiled.attribute)
            .filter(|a| fields.contains(&a.field) && a.subject != SubjectKind::File)
            .map(|a| AttributeRef {
                id: a.id().to_owned(),
                field: a.field.clone(),
                subject: a.subject,
            })
            .collect()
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
    pub(crate) fn new(comp: &Composition, attribute: &Attribute) -> Result<Self, crate::Error> {
        let id = attribute.id();
        let compile = |language: &str, value: &AttributeValue| {
            let fields = attribute
                .refs_in(language)
                .iter()
                .map(|r| r.field.clone())
                .collect();
            Block::compile(comp, id, &attribute.revision_in(language), value, fields)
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

    /// What each block reads, by the language it is declared for.
    pub(crate) fn reads(&self) -> Vec<(String, Reads)> {
        self.blocks()
            .map(|(language, block)| (language.to_owned(), block.reads.clone()))
            .collect()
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
    expression: Arc<SharedProgram>,
    reads: Reads,
    /// What the values depend on besides the attributes and the params.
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

    /// The value of the node `node`, none when it reads an attribute the
    /// node has not (so it has none either), or why there is none.
    fn value(
        &self,
        file: &FileScope<'_>,
        node: &dyn Val,
        module: Option<Var>,
    ) -> Result<Option<Value>, String> {
        let node = NodeScope::new(file, Some(node)).in_module(module);
        let mut scope = self.variables.library.new_inner_scope();
        scope.set_variable_resolver(&node);
        match self.expression.execute(&scope) {
            Ok(value) => Ok(Some(to_json(&value))),
            Err(e) => {
                let language = file.request().language();
                if self
                    .variables
                    .absent
                    .field(&e, language, &self.expression)
                    .is_some()
                {
                    return Ok(None);
                }
                Err(node.failure().map_or_else(|| e.to_string(), str::to_owned))
            }
        }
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
    Valued(BTreeMap<String, Data>),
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

/// What a walk over the attributes a block reads found.
enum Found {
    /// The values of each, in order; one the language has no block for has
    /// none.
    Values(Values),
    /// One failed: so does the block.
    Failed(String),
}

/// The key of the values of attribute `id` in `file`, spelled the same wherever
/// it is asked.
pub fn key(id: &str, file: &Path) -> String {
    subject_key(id, &slashed(file))
}

/// Sets the params of attributes in force at each of `files`.
pub fn set_params(
    graph: &mut Graph,
    files: &[&Path],
    params: AttributeParams,
) -> Result<(), Error> {
    let bytes = serde_json::to_vec(&params).map_err(|e| Error::Incomplete(e.to_string()))?;
    let configuration = hash::sha256(bytes);
    graph.set_input(
        &ATTRIBUTE_CONFIGURATIONS,
        &configuration,
        params,
        Durability::Volatile,
    )?;
    for file in files {
        graph.set_input(
            &ATTRIBUTE_CONFIGURATION,
            &slashed(file),
            configuration.clone(),
            Durability::Volatile,
        )?;
    }
    Ok(())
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

/// The values of the attributes `reads` in `file`. One that has no value for
/// the file's language, or for a node, is left out of what it is a field of:
/// what reads it there is not applicable. An attribute that failed makes the
/// read incomplete.
pub(crate) fn read(
    queries: &dyn Queries,
    reads: &[AttributeRef],
    file: &Path,
) -> Result<Values, lighthouse_plugin::Error> {
    match walk(reads, |read| pull(queries, &read.id, file))? {
        Found::Values(values) => Ok(values),
        Found::Failed(error) => Err(lighthouse_plugin::Error::Incomplete(format!(
            "execution error: {error}"
        ))),
    }
}

/// The value of attribute `id` for the node `node` of `file`, as the graph
/// holds it: none when the attribute has no value for the file's language or
/// for the node. An attribute that failed is an error that makes the read
/// incomplete.
pub(crate) fn value(
    queries: &dyn Queries,
    id: &str,
    file: &Path,
    node: &str,
) -> Result<Option<Data>, lighthouse_plugin::Error> {
    Ok(match pull(queries, id, file)?.as_ref() {
        Evaluated::Valued(values) => values.get(node).cloned(),
        Evaluated::NotApplicable => None,
        Evaluated::Failed(error) => {
            return Err(lighthouse_plugin::Error::Incomplete(format!(
                "execution error: {error}"
            )));
        }
    })
}

/// Puts the values of the attributes of `deps` into `value`: those of a file
/// into the file, those of symbols into the elements of its `symbols`.
pub(crate) fn inject_file(value: &mut Value, deps: &Values) {
    inject(value, deps, None);
    if let Some(symbols) = value.get_mut("symbols").and_then(Value::as_array_mut) {
        for symbol in symbols {
            let id = symbol.get("id").and_then(Value::as_str).map(str::to_owned);
            inject(symbol, deps, id.as_deref());
        }
    }
}

/// The subject at `place` of `attributes`, the node `id`, as a judgment reads it:
/// made with the values of the attributes of `deps` that are its fields when
/// one is a field of nodes, else as the graph holds it; none when it has no
/// attribute.
pub(crate) fn subject(
    natives: &Arc<Natives>,
    place: usize,
    deps: &Values,
    id: &str,
) -> Option<Selected> {
    let native = natives.at(place)?.native()?;
    Some(if reads_nodes(deps) {
        Selected::Made(overlaid(native, deps, id))
    } else {
        Selected::Held(Arc::clone(natives), place)
    })
}

/// The node `id` whose value is `value`, with the values of the attributes of
/// `deps` that are its fields.
pub(crate) fn node(mut value: Value, deps: &Values, id: &str) -> Var {
    if reads_nodes(deps) {
        inject(&mut value, deps, Some(id));
    }
    cel_var(&value)
}

/// The values of attribute `id` in `file`, counted as asked for.
pub(crate) fn pulled(graph: &Graph, id: &str, file: &str) -> Result<Arc<Evaluated>, Error> {
    Runtime::of(graph)?.count_attribute(id, |counter| counter.pulls += 1);
    graph.query(&ATTRIBUTE, &(id.to_owned(), file.to_owned()))
}

/// The fields the nodes related to the node of a check are read the attributes
/// of, at any hop.
pub(crate) fn related_attributes(needs: &Needs) -> BTreeSet<String> {
    needs
        .reads()
        .related
        .into_iter()
        .flat_map(|level| level.attributes)
        .collect()
}

/// The compiled attributes of the registry `graph` runs.
pub(crate) fn attributes_of(graph: &Graph) -> Result<&Attributes, Error> {
    Runtime::of(graph)?
        .registry()
        .pulling()
        .and_then(|pulling| (pulling as &dyn Any).downcast_ref::<Pulls>())
        .map(Pulls::attributes)
        .ok_or_else(|| Error::Unprovided("the compiled attributes of the registry".to_owned()))
}

/// The values of the attributes `reads`, each as `pull` gives it, up to the
/// first that failed.
fn walk<E>(
    reads: &[AttributeRef],
    mut pull: impl FnMut(&AttributeRef) -> Result<Arc<Evaluated>, E>,
) -> Result<Found, E> {
    let mut found = Vec::new();
    for read in reads {
        let values = pull(read)?;
        match values.as_ref() {
            Evaluated::Failed(error) => return Ok(Found::Failed(error.clone())),
            Evaluated::NotApplicable | Evaluated::Valued(_) => {
                found.push((read.field.clone(), read.subject, values));
            }
        }
    }
    Ok(Found::Values(found))
}

/// Whether one of the attributes of `deps` is a field of nodes, not of the
/// file.
fn reads_nodes(deps: &Values) -> bool {
    deps.iter()
        .any(|(_, subject, _)| *subject != SubjectKind::File)
}

/// The node `native` with the values of the attributes of `deps` that are its
/// fields, made without the JSON form in between.
fn overlaid(native: &Data, deps: &Values, id: &str) -> Var {
    let cel::Value::Map(map) = native.cel() else {
        return cel_var(&Value::Null);
    };
    let mut fields = (*map.map).clone();
    for (field, value) in fields_of(deps, Some(id)) {
        fields.insert(field.to_owned().into(), value.cel());
    }
    Var::try_from(cel::Value::Map(cel::objects::Map {
        map: Arc::new(fields),
    }))
    .unwrap_or_else(|_| Box::new(CelNull))
}

/// The values of the attributes of `deps` that are fields of the node `id` (the
/// file when `None`), by field.
fn fields_of<'d>(
    deps: &'d Values,
    id: Option<&'d str>,
) -> impl Iterator<Item = (&'d str, &'d Data)> {
    deps.iter().filter_map(move |(field, subject, values)| {
        let at = match (subject, id) {
            (SubjectKind::File, None) => "",
            (SubjectKind::File, Some(_)) | (_, None) => return None,
            (_, Some(id)) => id,
        };
        let Evaluated::Valued(values) = values.as_ref() else {
            return None;
        };
        Some((field.as_str(), values.get(at)?))
    })
}

/// Puts the values of the attributes of `deps` that are fields of the node
/// `id` (the file when `None`) into `value`.
fn inject(value: &mut Value, deps: &Values, id: Option<&str>) {
    let Some(map) = value.as_object_mut() else {
        return;
    };
    for (field, data) in fields_of(deps, id) {
        map.insert(field.to_owned(), data.json());
    }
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
    // An attribute without params does not depend on the configuration.
    let configured = match attribute.attribute.params {
        Some(_) => graph.query(&ATTRIBUTE_PARAMS, &(id.to_owned(), file.to_owned()))?,
        None => Arc::default(),
    };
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
    let deps = match walk(attribute.attribute.refs_in(&language), |dep| {
        pulled(graph, &dep.id, file)
    })? {
        Found::Values(deps) => deps,
        Found::Failed(error) => return Err(Stop::Failed(error)),
    };
    let pull = Pull::new(graph);
    let indexes = Queried::new(&pull);
    let over = Over {
        model: &view,
        indexes: &indexes,
        ws: &ws,
    };
    let request_file = if block.variables.needs.request_file()
        || attribute.attribute.subject == SubjectKind::File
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
        cel_var(&Value::Object(params)),
        request,
        block.variables.held(true),
    );
    let modules = block
        .variables
        .needs
        .request_module()
        .then(|| Builder::over(over, &block.variables.needs, &language));
    let mut values = BTreeMap::new();
    let limit = Runtime::of(graph)?.attribute_deadline();
    let mut judge = |node: &dyn Val, key: String| -> Result<(), Stop> {
        let late = || Stop::Late(format!("it took more than {}s", limit.as_secs_f64()));
        if started.elapsed() > limit {
            return Err(late());
        }
        let module = modules.as_ref().and_then(|builder| {
            let of = SymbolId::parse(&key)
                .map(|id| id.module().to_owned())
                .or_else(|| crate::base::file_module(over.model, over.model.file(path)?));
            builder.request_module(&common, of.as_deref())
        });
        if let Some(result) = block.value(&common, node, module).map_err(Stop::Failed)? {
            *nodes += 1;
            values.insert(key, Data::from(&result));
        }
        if started.elapsed() > limit {
            return Err(late());
        }
        Ok(())
    };
    // A supported attribute whose nodes are no symbols is of the file.
    let subject_kind = attribute.attribute.subject;
    match subject_kind.is_symbol().then(|| subject_kind.name()) {
        None => {
            let value = request_file
                .as_ref()
                .ok_or_else(|| Stop::unprovided(format!("`{file}` as a value")))?;
            judge(value.as_ref(), String::new())?;
        }
        Some(kind) => {
            // Built here, not read as the node the rules read: a node would
            // keep the subjects for the whole run, and only this evaluation
            // reads them.
            let natives = Arc::new(native(
                graph,
                &(kind.to_owned(), block.class(), file.to_owned()),
            )?);
            for (place, id) in natives.ids().enumerate() {
                if let Some(node) = subject(&natives, place, &deps, id) {
                    judge(node.val(), id.to_owned())?;
                }
            }
        }
    }
    Ok(Evaluated::Valued(values))
}

fn configured(graph: &Graph, (id, file): &(String, String)) -> Result<Options, Error> {
    let unprovided = || Error::Unprovided(format!("the params of `{id}` in `{file}`"));
    let configuration = graph
        .input(&ATTRIBUTE_CONFIGURATION, file)?
        .ok_or_else(unprovided)?;
    let params = graph
        .input(&ATTRIBUTE_CONFIGURATIONS, &configuration)?
        .ok_or_else(unprovided)?;
    Ok(params.get(id).cloned().unwrap_or_default())
}

/// The file as an expression sees it, with the values of the attributes of
/// files it reads.
fn file_value(
    graph: &Graph,
    over: Over<'_>,
    block: &Block,
    path: &Path,
    language: &str,
    deps: &Values,
) -> Result<Var, Stop> {
    let file: &File = over
        .model
        .file(path)
        .ok_or_else(|| Stop::unprovided(format!("`{}` in the model", path.display())))?;
    let text = lighthouse_spec::text(graph, &path.to_string_lossy())?
        .ok_or_else(|| Stop::unprovided(format!("the text of `{}`", path.display())))?;
    let text = Text::lazy(|| Ok(Arc::new(Some(text.clone()))));
    let wanted = related_attributes(&block.variables.needs);
    let refs = if wanted.is_empty() {
        Vec::new()
    } else {
        attributes_of(graph)?.refs_of(&wanted)
    };
    let pull = Pull::new(graph);
    let builder =
        Builder::over(over, &block.variables.needs, language).with_attributes(&refs, &pull);
    let mut value = builder.file(file, &text);
    // What the providers could not say now is no value of the attribute.
    if let Some(error) = builder.failure() {
        return Err(Stop::incomplete(error.to_string()));
    }
    inject_file(&mut value, deps);
    Ok(cel_var(&value))
}

#[cfg(test)]
mod tests;
