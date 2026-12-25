use std::{collections::BTreeSet, rc::Rc};

use cel::Env;
use lighthouse_model::{
    Incomplete, LineIndex,
    ucm::{Fragment, Module, Place, Symbol, SymbolId},
};
use lighthouse_plugin::{
    CelLibraryManifest, Error, Fragments, HostFile, Indexed, LanguageManifest, LanguageProvider,
    Region, Source, Unit, Workspace,
};

mod analysis;
mod source;

use analysis::{Analysis, external_module, function_catalog};
use source::{FileDraft, Part, RegionExpression, VariableDecl, host_span};

pub(crate) struct Language {
    manifest: LanguageManifest,
}

/// What the analysis of the regions of one unit found.
#[derive(Default)]
struct Output {
    fragments: Vec<Fragment>,
    incomplete: Vec<Incomplete>,
}

impl Language {
    pub(crate) fn new() -> Self {
        let mut manifest = LanguageManifest::new("cel", Vec::new());
        manifest.aliases = vec!["cel".to_owned()];
        manifest.capabilities = [
            lighthouse_model::ucm::Capability::SemanticReferences,
            lighthouse_model::ucm::Capability::Extent,
            lighthouse_model::ucm::Capability::CompleteReferences,
            lighthouse_model::ucm::Capability::Overlays,
        ]
        .to_vec();
        Self {
            manifest: manifest.with_comments(lighthouse_plugin::Comments::line("//")),
        }
    }
}

impl Default for Language {
    fn default() -> Self {
        Self::new()
    }
}

impl LanguageProvider for Language {
    fn manifest(&self) -> &LanguageManifest {
        &self.manifest
    }

    fn index(&self, workspace: &Workspace, units: &[Unit], _: &[String]) -> Result<Indexed, Error> {
        let mut indexed = Indexed::default();
        for unit in units {
            let embedded: Vec<HostFile> = unit
                .files
                .iter()
                .filter(|source| !source.regions.is_empty())
                .map(|source| HostFile {
                    file: source.file.clone(),
                    text: source.text.to_owned(),
                    regions: source.regions.to_vec(),
                })
                .collect();
            let mut output = Output::default();
            if !embedded.is_empty() {
                index_embedded_sources(&workspace.cel_libraries, &embedded, &mut output);
            }
            let mut fragments = Fragments::new(unit.id, output.fragments);
            fragments.incomplete = output.incomplete;
            indexed.units.push(fragments);
        }
        Ok(indexed)
    }
}

fn index_embedded_sources(
    libraries: &[CelLibraryManifest],
    files: &[HostFile],
    output: &mut Output,
) {
    let env = Env::stdlib();
    let hosts: Vec<LineIndex> = files
        .iter()
        .map(|file| LineIndex::new(&file.text))
        .collect();
    let drafts = drafts(files, &hosts, output);
    let mut external = function_catalog(libraries);
    for draft in &drafts {
        let mut fragment = draft.fragment.clone();
        let blocks: BTreeSet<String> = draft
            .expressions
            .iter()
            .map(|expression| expression.scope.clone())
            .chain(
                draft
                    .variables
                    .iter()
                    .map(|variable| variable.scope.clone()),
            )
            .collect();
        let mut analysis = Analysis::new(&draft.variables, libraries, &mut external).blocks(blocks);
        declare_variables(&mut fragment, draft);
        index_expressions(&env, &mut analysis, &mut fragment, draft, output);
        output.fragments.push(fragment);
    }
    if external.is_empty() {
        return;
    }
    let modules: BTreeSet<String> = external
        .values()
        .map(|(symbol, _)| external_module(symbol))
        .collect();
    output.fragments.push(Fragment {
        modules: modules
            .into_iter()
            .map(|path| Module {
                name: path.rsplit('/').next().map(str::to_owned),
                path,
                test_of: None,
                language: None,
                example: false,
            })
            .collect(),
        symbols: external
            .values()
            .map(|(symbol, _)| symbol.clone())
            .collect(),
        places: external.into_values().map(|(_, place)| place).collect(),
        ..Fragment::default()
    });
}

fn drafts<'a>(
    files: &'a [HostFile],
    hosts: &'a [LineIndex<'a>],
    output: &mut Output,
) -> Vec<FileDraft<'a>> {
    let mut drafts = Vec::new();
    for (file, host) in files.iter().zip(hosts) {
        let source = Source {
            file: &file.file,
            text: &file.text,
            regions: &[],
        };
        let mut draft = FileDraft::empty(&source, host);
        let mut indexed = false;
        let mut ordered: Vec<_> = file
            .regions
            .iter()
            .map(|region| (region.source_range, &region.id))
            .collect();
        ordered.sort_unstable();
        for embedded in &file.regions {
            // Its count among the regions of the file, in the order they stand.
            let count = ordered.partition_point(|at| *at < (embedded.source_range, &embedded.id));
            match add_source(&mut draft, file, embedded, count) {
                Ok(()) => indexed = true,
                Err(reason) => output.incomplete.push(Incomplete::new(
                    file.file.path.clone(),
                    format!("source {}: {reason}", embedded.id),
                )),
            }
        }
        if indexed {
            drafts.push(draft);
        }
    }
    drafts
}

fn add_source<'a>(
    draft: &mut FileDraft<'a>,
    file: &HostFile,
    source: &'a Region,
    count: usize,
) -> Result<(), String> {
    let template = match source.syntax.as_deref() {
        None => None,
        Some("template") => Some(template_parts(&source.text)?),
        Some(syntax) => return Err(format!("CEL does not support embedded syntax {syntax}")),
    };
    let context = &source.context;
    if let Some(declaration) = context.get("declaration") {
        return declare_name(draft, file, source, count, declaration);
    }
    let variable = context.get("variable");
    let name = variable
        .and_then(|value| metadata_string_opt(value, "name"))
        .or_else(|| metadata_string_opt(context, "name"))
        .unwrap_or_else(|| source_name(source));
    let (document, key) = names(source, &file.file.path, count);
    let scope = block_scope(&source.node_pointer);
    let is_variable = variable.is_some();
    let declared = metadata_bool(context, "declared") && !is_variable;
    let map = source.map(draft.host)?;
    let part = Part {
        map: Rc::new(map),
        host: draft.host,
        text: &source.text,
        start: 0,
    };
    let kind = if is_variable {
        lighthouse_model::ucm::SymbolKind::Var
    } else {
        lighthouse_model::ucm::SymbolKind::Function
    };
    let id = SymbolId::new(&draft.module, &[&document, &key], "expression", kind);
    variable_decl(draft, source, (&document, &scope), &name, &id);
    if let Some(template) = template {
        for (index, (start, end)) in template.into_iter().enumerate() {
            let id = SymbolId::new(
                &draft.module,
                &[&document, &key, &index.to_string()],
                "expression",
                lighthouse_model::ucm::SymbolKind::Function,
            );
            draft.expressions.push(RegionExpression {
                doc_id: document.clone(),
                scope: scope.clone(),
                id,
                source: Part {
                    text: &source.text[start..end],
                    start,
                    ..part.clone()
                },
                name: name.clone(),
                declared,
                summarized: declared || is_variable,
            });
        }
    } else {
        draft.expressions.push(RegionExpression {
            doc_id: document,
            scope,
            id,
            source: part,
            name,
            declared,
            summarized: declared || is_variable,
        });
    }
    Ok(())
}

fn variable_decl(
    draft: &mut FileDraft,
    source: &Region,
    (document, scope): (&str, &str),
    name: &str,
    id: &SymbolId,
) {
    let Some(value) = source.context.get("variable") else {
        return;
    };
    let position = |key: &str, fallback: u32| {
        value
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(fallback as u64) as usize
    };
    let name_start = position("nameStart", source.source_range[0]);
    let name_end = position("nameEnd", name_start as u32);
    let extent_start = position("extentStart", source.source_range[0]);
    let extent_end = position("extentEnd", source.source_range[1]);
    draft.variables.push(VariableDecl {
        doc_id: document.to_owned(),
        scope: scope.to_owned(),
        name: name.to_owned(),
        kind: lighthouse_model::ucm::SymbolKind::Var,
        id: id.clone(),
        span: host_span(draft.host, name_start, name_end),
        extent: host_span(draft.host, extent_start, extent_end),
    });
}

/// A name an author declares that holds no expression: a params key of a
/// rule or an attribute, or the field of an attribute. Reads of `params.<key>`
/// resolve to the first.
fn declare_name(
    draft: &mut FileDraft,
    file: &HostFile,
    source: &Region,
    count: usize,
    declaration: &serde_json::Value,
) -> Result<(), String> {
    let kind = match declaration.get("kind").and_then(serde_json::Value::as_str) {
        Some("param") => lighthouse_model::ucm::SymbolKind::Const,
        Some("field") => lighthouse_model::ucm::SymbolKind::Field,
        other => return Err(format!("unknown declaration kind {other:?}")),
    };
    let name = metadata_string_opt(declaration, "name")
        .ok_or_else(|| "a declaration has no name".to_owned())?;
    let position = |key: &str| {
        declaration
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .map(|at| at as usize)
    };
    let extent_start = position("extentStart").unwrap_or(source.source_range[0] as usize);
    let extent_end = position("extentEnd").unwrap_or(source.source_range[1] as usize);
    let (name_start, name_end) = match (position("nameStart"), position("nameEnd")) {
        (Some(start), Some(end)) => (start, end),
        // Without explicit offsets the name is the mapping key before the
        // value. When it is not (a comment between the key and the value, a
        // flow mapping), the span is zero-width at the extent start: the
        // symbol still exists, only its name span is not narrower than its
        // extent.
        _ => key_before(&file.text, extent_start, &name).unwrap_or((extent_start, extent_start)),
    };
    let (document, key) = names(source, &file.file.path, count);
    let id = SymbolId::new(&draft.module, &[&document, &key], &name, kind);
    draft.variables.push(VariableDecl {
        doc_id: document,
        scope: String::new(),
        name,
        kind,
        id,
        span: host_span(draft.host, name_start, name_end),
        extent: host_span(draft.host, extent_start, extent_end),
    });
    Ok(())
}

/// Where the mapping key `name` stands in `text` before `value_start`: the
/// word before the `:` that precedes the value, when it is the name.
fn key_before(text: &str, value_start: usize, name: &str) -> Option<(usize, usize)> {
    let before = text.get(..value_start)?.trim_end();
    let before = before.strip_suffix(':')?.trim_end();
    let before = before.strip_suffix(['"', '\'']).unwrap_or(before);
    let start = before.strip_suffix(name)?.len();
    Some((start, start + name.len()))
}

/// The block of a document that holds the expression at `pointer`: the
/// pointer cut after its first `check`, `fix` or `value` segment, such as
/// `/documents/0/spec/languages/go/check`; empty for an expression outside
/// every block. The variables of a block are its own.
fn block_scope(pointer: &str) -> String {
    let mut end = 0;
    for segment in pointer.split_inclusive('/') {
        end += segment.len();
        if matches!(segment.trim_end_matches('/'), "check" | "fix" | "value") {
            return pointer[..end].trim_end_matches('/').to_owned();
        }
    }
    String::new()
}

/// The document of a region and its key in it, which name its symbols. A
/// region whose context names no document is named by its `count`, which
/// stays when what the file has around it changes.
fn names(source: &Region, path: &std::path::Path, count: usize) -> (String, String) {
    match named_document(&source.context) {
        Some(document) => (document, source.id.clone()),
        None => (format!("{}:{count}", path.display()), count.to_string()),
    }
}

/// The document a context names, itself or by its identity.
fn named_document(context: &serde_json::Value) -> Option<String> {
    metadata_string_opt(context, "document")
        .or_else(|| context.get("identity").map(identity_document))
}

/// The document of an identity: `Kind:name` when it has both, which is how
/// the analysis names the pack a rule belongs to (`Rule:<pack>/<name>`
/// and `Pack:<pack>`); the identity as JSON otherwise.
fn identity_document(identity: &serde_json::Value) -> String {
    let field = |key| identity.get(key).and_then(serde_json::Value::as_str);
    match (field("kind"), field("name")) {
        (Some(kind), Some(name)) => format!("{kind}:{name}"),
        _ => identity.to_string(),
    }
}

fn metadata_string_opt(value: &serde_json::Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
}

fn source_name(source: &Region) -> String {
    source
        .node_pointer
        .rsplit('/')
        .next()
        .unwrap_or("expression")
        .replace("~1", "/")
        .replace("~0", "~")
}

fn metadata_bool(value: &serde_json::Value, key: &str) -> bool {
    value
        .get(key)
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

fn template_parts(text: &str) -> Result<Vec<(usize, usize)>, String> {
    let mut parts = Vec::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let open = text[cursor..].find("{{").map(|at| cursor + at);
        let close = text[cursor..].find("}}").map(|at| cursor + at);
        if let Some(close) = close
            && open.is_none_or(|open| close < open)
        {
            return Err("template has a closing delimiter without an opening delimiter".to_owned());
        }
        let Some(open) = open else {
            break;
        };
        let start = open + 2;
        let end = text[start..]
            .find("}}")
            .map(|at| start + at)
            .ok_or_else(|| "template has an unclosed expression".to_owned())?;
        let inner = &text[start..end];
        let trimmed_start = start + inner.len() - inner.trim_start().len();
        let trimmed_end = end - inner.len() + inner.trim_end().len();
        if trimmed_start >= trimmed_end {
            return Err("template contains an empty expression".to_owned());
        }
        parts.push((trimmed_start, trimmed_end));
        cursor = end + 2;
    }
    Ok(parts)
}

fn declare_variables(fragment: &mut Fragment, draft: &FileDraft) {
    for variable in &draft.variables {
        declare(fragment, variable.symbol(&draft.file));
    }
}

fn index_expressions(
    env: &Env,
    analysis: &mut Analysis<'_>,
    fragment: &mut Fragment,
    draft: &FileDraft,
    output: &mut Output,
) {
    for expression in &draft.expressions {
        if let Err(reason) = index_expression(env, analysis, fragment, draft, expression) {
            output
                .incomplete
                .push(Incomplete::new(draft.file.path.clone(), reason));
        }
    }
}

/// Adds what one expression declares and refers to; why it cannot otherwise.
fn index_expression(
    env: &Env,
    analysis: &mut Analysis<'_>,
    fragment: &mut Fragment,
    draft: &FileDraft,
    expression: &RegionExpression,
) -> Result<(), String> {
    if expression.declared {
        declare(fragment, expression.symbol(&draft.file)?);
    }
    match env.compile(expression.source.text) {
        Ok(program) => {
            let (summary, references) = analysis.run(
                &program,
                &expression.source,
                &expression.id,
                (&expression.doc_id, &expression.scope),
            )?;
            if expression.summarized {
                fragment.functions.push(summary);
            }
            fragment.references.extend(references);
            Ok(())
        }
        Err(error) => {
            let at = expression
                .source
                .span(0, expression.source.text.len())?
                .start;
            Err(format!(
                "CEL expression at {}:{} does not parse: {error}",
                at.line, at.col
            ))
        }
    }
}

fn declare(fragment: &mut Fragment, (symbol, place): (Symbol, Place)) {
    fragment.symbols.push(symbol);
    fragment.places.push(place);
}

#[cfg(test)]
mod tests;
