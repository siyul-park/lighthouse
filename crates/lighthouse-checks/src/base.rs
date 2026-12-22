//! The code model as the values a rule's expressions see. Every field is
//! present for every value (an absent owner is the empty string), so an
//! expression never has to ask whether a field exists.

use std::path::Path;

use lighthouse_model::{
    Document, Position, Span,
    ucm::{
        Condition, Flow, FlowKind, Model, Module, Node, Reference, Symbol, SymbolId, SymbolKind,
        Target, Visibility,
    },
};

use crate::{
    layout::{is_declaration, owner_key},
    modules::Declared,
    text,
};
use serde_json::{Value, json};

const POS_LINE: u64 = 1 << 20;

/// The fields of a document that no file states and the engine works out, for
/// a run in which a check reads them: what a rule is proven to
/// contradict (`conflicts`) and the conflicts its examples declare
/// (`candidates`).
pub(crate) const COMPUTED_RULE_ATTRIBUTES: [&str; 2] = ["conflicts", "candidates"];

/// The span of a declaration whose place the model does not hold.
const UNPLACED: Span = Span {
    start: Position { line: 1, col: 1 },
    end: Position { line: 1, col: 1 },
};

/// What the target of a reference is called.
pub(crate) struct Named<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub qualified_name: &'a str,
}

pub(crate) fn visibility(v: Visibility) -> &'static str {
    match v {
        Visibility::Public => "public",
        Visibility::Private => "private",
        Visibility::Internal => "internal",
    }
}

/// A position as one number that orders like (line, column).
pub(crate) fn pos(p: Position) -> u64 {
    u64::from(p.line) * POS_LINE + u64::from(p.col)
}

/// Where a declaration is: the span of its place, which moves with any edit
/// above it.
pub(crate) fn span_of(project: &dyn Model, id: &SymbolId) -> Span {
    project.place(id).map_or(UNPLACED, |place| place.span)
}

/// The whole declaration, from its first doc comment or attribute to its last
/// token; its span where the provider does not report the extent.
pub(crate) fn extent_of(project: &dyn Model, id: &SymbolId) -> Span {
    project.place(id).map_or(UNPLACED, |place| place.whole())
}

/// The fields that identify a declaration, for the nodes of a list.
pub(crate) fn node(project: &dyn Model, s: &Symbol) -> Value {
    shaped(project, s, true, &|_| true)
}

/// The stem of a file: what its provider states, else its name without the
/// extension. A provider leaves out of it what the language reads as no part
/// of the name, such as Go's build constraint suffixes.
pub(crate) fn file_stem(project: &dyn Model, file: &Path) -> String {
    project
        .file(file)
        .and_then(|f| f.stem.clone())
        .or_else(|| {
            file.file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
        })
        .unwrap_or_default()
}

pub(crate) fn symbol(project: &dyn Model, s: &Symbol) -> Value {
    symbol_with(project, s, true, &|_| true)
}

/// A symbol as [`symbol`] has it, with the fields that are where it is and
/// what it says (`doc` too) only when `placed`, and only the fields `want`
/// names, and its id.
pub(crate) fn symbol_with(
    project: &dyn Model,
    s: &Symbol,
    placed: bool,
    want: &dyn Fn(&str) -> bool,
) -> Value {
    let mut value = shaped(project, s, placed, want);
    let Some(map) = value.as_object_mut() else {
        return value;
    };
    if want("language") {
        let lang = project
            .language_of(s)
            .map_or_else(String::new, str::to_owned);
        map.insert("language".to_owned(), json!(lang));
    }
    if want("module_forms") {
        let module = project.module(s.id.module());
        let last = module.map_or_else(
            || {
                s.id.module()
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_owned()
            },
            |m| m.path.rsplit('/').next().unwrap_or(&m.path).to_owned(),
        );
        let spelled = module
            .and_then(|m| m.name.clone())
            .unwrap_or_else(|| last.clone());
        let forms = if module.is_some() {
            json!([
                { "name": spelled, "key": text::key(&spelled) },
                { "name": last, "key": text::key(&last) },
            ])
        } else {
            json!([])
        };
        map.insert("module_forms".to_owned(), forms);
    }
    if placed && want("doc") {
        let doc = project
            .place(&s.id)
            .and_then(|p| p.doc.clone())
            .unwrap_or_default();
        map.insert("doc".to_owned(), json!(doc));
    }
    value
}

/// A symbol with its function summary; the metrics are zero for a symbol
/// that has no body.
pub(crate) fn function(
    project: &dyn Model,
    s: &Symbol,
    want: &dyn Fn(&str) -> bool,
) -> Option<Value> {
    let summary = project.function(&s.id)?;
    let mut value = extended(
        symbol(project, s),
        json!({
        "statements": summary.statements,
        "top_level": summary.top_level,
        "max_nesting": summary.max_nesting,
        "tokens": summary.tokens,
        }),
    );
    // A list for each body and a place, so each is made only for who reads it.
    if want("flow") {
        value["flow"] = summary.flow.iter().map(construct).collect();
    }
    if want("body") {
        value["body"] = project
            .place(&s.id)
            .and_then(|p| p.body)
            .map_or(Value::Null, range);
    }
    Some(value)
}

/// The ids of `references`, the references of `file` in order: `<from>#<kind>#<qualified_name>#<n>`
/// with `n` counting the equal ones the holder has, so an edit elsewhere moves
/// none. A module holds by the path of its file.
pub(crate) fn reference_ids<'a>(
    file: &Path,
    references: impl Iterator<Item = &'a Reference>,
) -> Vec<String> {
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    references
        .map(|r| {
            let from = match &r.from {
                Node::Module(_) => path(file),
                Node::Symbol(id) => id.as_str().to_owned(),
            };
            let head = format!("{from}#{}#{}", r.kind.as_str(), qualified_of(&r.to));
            let n = seen.entry(head.clone()).or_insert(0);
            *n += 1;
            format!("{head}#{n}")
        })
        .collect()
}

/// A reference as the expressions see it, standing in `file` with the `id`,
/// its `from` as a node related to another has it.
pub(crate) fn reference(project: &dyn Model, r: &Reference, file: &Path, id: &str) -> Value {
    let to = match &r.to {
        Target::Resolved(n) => graph_node(project, n),
        // A name nothing in the project declares.
        Target::Path(p) => {
            let named = named(project, &r.to);
            let module = p.split_once("::").map_or("", |(module, _)| module);
            json!({
                "kind": "", "id": named.id, "module": module, "name": named.name,
                "qualified_name": named.qualified_name, "external": r.external,
            })
        }
    };
    json!({
        "kind": r.kind.as_str(),
        "resolution": serde_json::to_value(r.resolution).unwrap_or(Value::Null),
        "from": graph_node(project, &r.from),
        "to": to,
        "id": id,
        "file": path(file),
        "line": r.span.start.line,
        "col": r.span.start.col,
    })
}

/// The id of what `target` names, its name and its `::` path.
pub(crate) fn named<'a>(project: &'a dyn Model, target: &'a Target) -> Named<'a> {
    let (id, name, qualified_name) = match target {
        Target::Resolved(Node::Module(m)) => (m.as_str(), m.as_str(), m.as_str()),
        Target::Resolved(Node::Symbol(id)) => (
            id.as_str(),
            project.symbol(id).map_or("", |s| s.name.as_str()),
            id.qualified(),
        ),
        // The name is what ends the path.
        Target::Path(p) => (p.as_str(), p.rsplit("::").next().unwrap_or(p), p.as_str()),
    };
    Named {
        id,
        name,
        qualified_name,
    }
}

/// A document of the project, such as a rule: its name, the pack its name
/// puts it in, and where it is written, with the fields in `known`, the attributes
/// the engine worked out for it (an object, merged in).
pub(crate) fn document(d: &Document, known: Option<&Value>) -> Value {
    let pack = d.name.split_once('/').map_or(d.name.as_str(), |(p, _)| p);
    let mut value = json!({
        "name": d.name,
        "kind": d.kind,
        "pack": pack,
        "labels": d.labels,
        "uid": d.uid.clone().unwrap_or_default(),
        "file": path(&d.file),
        "line": d.at.line,
    });
    if let (Some(fields), Some(map)) = (known.and_then(Value::as_object), value.as_object_mut()) {
        map.extend(fields.iter().map(|(k, v)| (k.clone(), v.clone())));
    }
    value
}

/// The module of the symbol of `file` that comes first by position, which is
/// the module its subjects are in; `None` for a file that declares none.
pub(crate) fn file_module(
    project: &dyn Model,
    file: &lighthouse_model::ucm::File,
) -> Option<String> {
    project
        .symbols_in(&file.path)
        .min_by(|a, b| {
            (span_of(project, &a.id).start, &a.id).cmp(&(span_of(project, &b.id).start, &b.id))
        })
        .map(|s| s.id.module().to_owned())
}

pub(crate) fn module(m: &Module, declared: &Declared) -> Value {
    json!({
        "path": m.path,
        "name": m.name.clone().unwrap_or_else(|| m.path.clone()),
        "language": declared.lang,
        "test_of": m.test_of.clone().unwrap_or_default(),
        "files": declared.files.len(),
        "lines": declared.lines,
        "dependents": declared.dependents,
        "declares": declared.declares,
        "children": declared.children,
    })
}

pub(crate) fn file(project: &dyn Model, f: &lighthouse_model::ucm::File, lines: usize) -> Value {
    let functions = project
        .symbols_in(&f.path)
        .filter(|s| matches!(s.kind, SymbolKind::Function | SymbolKind::Method))
        .count();
    json!({
        "path": path(&f.path),
        "language": f.analysis_language(),
        "test": f.test,
        "generated": f.generated,
        "lines": lines,
        "functions": functions,
    })
}

/// A control-flow construct as expressions read it: every key, whatever the
/// provider left out.
fn construct(flow: &Flow) -> Value {
    let to = flow.to.as_deref().map(|to| {
        let qualified =
            SymbolId::parse(to).map_or_else(|| to.to_owned(), |id| id.qualified().to_owned());
        let name = qualified.rsplit("::").next().unwrap_or_default().to_owned();
        (name, qualified)
    });
    let (name, qualified) = to.unwrap_or_default();
    let condition = match (flow.kind, flow.condition) {
        (FlowKind::If | FlowKind::ElseIf, Some(Condition::Value)) => "value",
        (FlowKind::If | FlowKind::ElseIf, None) => "comparison",
        _ => "",
    };
    let mut value = json!(flow);
    value["then"] = flow.then.map_or_else(|| json!(""), |then| json!(then));
    value["to"] = json!({ "name": name, "qualified_name": qualified });
    value["condition"] = json!(condition);
    value
}

/// A range as the parser states it: `start` and the exclusive `end`.
fn range(span: Span) -> Value {
    let at = |p: Position| json!({ "line": p.line, "col": p.col });
    json!({ "start": at(span.start), "end": at(span.end) })
}

/// A node with its place fields (`line`, `col`, `pos`, `end_line` and
/// `documented`) only when `placed`: without them it is the declaration's
/// shape, which a body edit leaves as it was. Only the fields `want` names
/// are made, and the id.
fn shaped(project: &dyn Model, s: &Symbol, placed: bool, want: &dyn Fn(&str) -> bool) -> Value {
    let mut map = serde_json::Map::new();
    let mut put = |name: &str, value: &dyn Fn() -> Value| {
        if name == "id" || want(name) {
            map.insert(name.to_owned(), value());
        }
    };
    let owner = || s.owner.as_ref().and_then(|o| project.symbol(o));
    let file = || project.file(&s.file);
    put("id", &|| json!(s.id.as_str()));
    put("qualified_name", &|| json!(s.id.qualified()));
    put("name", &|| json!(s.name));
    put("name_key", &|| json!(text::key(&s.name)));
    put("kind", &|| json!(s.kind.as_str()));
    put("visibility", &|| json!(visibility(s.visibility)));
    put("owner_kind", &|| {
        json!(owner().map_or("", |o| o.kind.as_str()))
    });
    put("owner_visibility", &|| {
        json!(owner().map_or("", |o| visibility(o.visibility)))
    });
    put("file", &|| json!(path(&s.file)));
    // The stem of the declaring file: its name without the extension and
    // what its language ignores in a name (Go's build constraint suffixes).
    put("file_stem", &|| json!(file_stem(project, &s.file)));
    put("module", &|| json!(s.id.module()));
    put("test", &|| json!(project.in_test(&s.id)));
    put("file_test", &|| json!(file().is_some_and(|f| f.test)));
    put("generated", &|| json!(file().is_some_and(|f| f.generated)));
    put("owner_key", &|| json!(owner_key(s).unwrap_or_default()));
    put("declaration", &|| json!(is_declaration(project, s)));
    // The method implements one a trait or interface declares elsewhere:
    // its placement and ownership are that declaration's, as the provider says.
    put("implementation", &|| json!(s.implementation));
    if placed {
        let place = project.place(&s.id);
        let span = place.map_or(UNPLACED, |p| p.span);
        put("line", &|| json!(span.start.line));
        put("col", &|| json!(span.start.col));
        put("pos", &|| json!(pos(span.start)));
        put("end_line", &|| json!(span.end.line));
        put("documented", &|| {
            json!(place.is_some_and(|p| p.doc.is_some()))
        });
    }
    Value::Object(map)
}

/// `value` with the fields of the object `extra` added.
fn extended(mut value: Value, extra: Value) -> Value {
    if let (Some(into), Value::Object(extra)) = (value.as_object_mut(), extra) {
        into.extend(extra);
    }
    value
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn qualified_of(target: &Target) -> &str {
    match target {
        Target::Resolved(Node::Module(m)) => m,
        Target::Resolved(Node::Symbol(id)) => id.qualified(),
        Target::Path(p) => p,
    }
}

fn graph_node(project: &dyn Model, n: &Node) -> Value {
    match n {
        Node::Module(m) => {
            json!({ "kind": "module", "id": m, "module": m, "name": m, "qualified_name": m, "external": false })
        }
        Node::Symbol(id) => {
            let name = project.symbol(id).map_or("", |s| s.name.as_str());
            json!({
                "kind": "symbol", "id": id.as_str(), "module": id.module(), "name": name,
                "qualified_name": id.qualified(), "external": false,
            })
        }
    }
}
