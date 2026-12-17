use std::{collections::BTreeSet, sync::Arc};

use cel::Env;
use lighthouse_model::{
    Incomplete,
    ucm::{Edge, EdgeKind, Fragment, Module, Node, Place, Resolution, Symbol, SymbolId, Target},
};
use lighthouse_plugin::{
    CelLibraryManifest, EmbeddedFile, EmbeddedRegion, Error, Fragments, Indexed, LanguageManifest,
    LanguageProvider, Source, Unit, Workspace,
};

mod analysis;
mod source;

use analysis::{Analysis, external_module, function_catalog};
use source::{FileDraft, Host, MappedText, Snippet, VariableDecl};

pub struct Language {
    manifest: LanguageManifest,
}

/// What the analysis of the regions of one unit found.
#[derive(Default)]
struct Output {
    fragments: Vec<Fragment>,
    incomplete: Vec<Incomplete>,
}

impl Language {
    pub fn new() -> Self {
        let mut manifest = LanguageManifest::new("cel", Vec::new());
        manifest.aliases = vec!["cel".to_owned()];
        manifest.capabilities = [
            lighthouse_model::ucm::Capability::SemanticEdges,
            lighthouse_model::ucm::Capability::Extent,
            lighthouse_model::ucm::Capability::ReferenceSites,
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
            let embedded: Vec<EmbeddedFile> = unit
                .files
                .iter()
                .filter(|source| !source.regions.is_empty())
                .map(|source| EmbeddedFile {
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
    files: &[EmbeddedFile],
    output: &mut Output,
) {
    let env = Env::stdlib();
    let drafts = drafts(files, output);
    let mut external = function_catalog(libraries);
    for draft in &drafts {
        let mut fragment = draft.fragment.clone();
        let blocks: BTreeSet<String> = draft
            .snippets
            .iter()
            .map(|snippet| snippet.scope.clone())
            .chain(
                draft
                    .variables
                    .iter()
                    .map(|variable| variable.scope.clone()),
            )
            .collect();
        let mut analysis = Analysis::new(&draft.variables, libraries, &mut external).blocks(blocks);
        declare_variables(&mut fragment, draft);
        index_snippets(&env, &mut analysis, &mut fragment, draft, output);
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

fn drafts(files: &[EmbeddedFile], output: &mut Output) -> Vec<FileDraft> {
    let mut drafts = Vec::new();
    for file in files {
        let source = Source {
            file: &file.file,
            text: &file.text,
            regions: &[],
        };
        let mut draft = FileDraft::empty(&source);
        let mut indexed = false;
        for embedded in &file.regions {
            match add_source(&mut draft, file, embedded) {
                Ok(()) => indexed = true,
                Err(reason) => output.incomplete.push(Incomplete {
                    path: Some(file.file.path.clone()),
                    provider: None,
                    reason: format!("source {}: {reason}", embedded.id),
                }),
            }
        }
        if indexed {
            drafts.push(draft);
        }
    }
    drafts
}

fn add_source(
    draft: &mut FileDraft,
    file: &EmbeddedFile,
    source: &EmbeddedRegion,
) -> Result<(), String> {
    let template = match source.syntax.as_deref() {
        None => None,
        Some("template") => Some(template_parts(&source.text)?),
        Some(syntax) => return Err(format!("CEL does not support embedded syntax {syntax}")),
    };
    let context = &source.context;
    if let Some(declaration) = context.get("declaration") {
        return declare_name(draft, file, source, declaration);
    }
    let variable = context.get("variable");
    let name = variable
        .and_then(|value| metadata_string_opt(value, "name"))
        .or_else(|| metadata_string_opt(context, "name"))
        .unwrap_or_else(|| source_name(source));
    let document = source_document(context, &file.file.path, &source.node_pointer);
    let scope = block_scope(&source.node_pointer);
    let is_variable = variable.is_some();
    let declared = metadata_bool(context, "declared") && !is_variable;
    let mapped = mapped_source(source, &draft.host);
    let kind = if is_variable {
        lighthouse_model::ucm::SymbolKind::Var
    } else {
        lighthouse_model::ucm::SymbolKind::Function
    };
    let id = SymbolId::new(&draft.module, &[&document, &source.id], "expression", kind);
    variable_decl(draft, source, (&document, &scope), &name, &id);
    if let Some(template) = template {
        for (index, (start, end)) in template.into_iter().enumerate() {
            let id = SymbolId::new(
                &draft.module,
                &[&document, &source.id, &index.to_string()],
                "expression",
                lighthouse_model::ucm::SymbolKind::Function,
            );
            draft.snippets.push(Snippet {
                doc_id: document.clone(),
                scope: scope.clone(),
                id,
                source: mapped.slice(start, end),
                name: name.clone(),
                declared,
                summarized: declared || is_variable,
            });
        }
    } else {
        draft.snippets.push(Snippet {
            doc_id: document,
            scope,
            id,
            source: mapped,
            name,
            declared,
            summarized: declared || is_variable,
        });
    }
    Ok(())
}

fn mapped_source(source: &EmbeddedRegion, host: &Arc<Host>) -> MappedText {
    let [source_start, source_end] = source.source_range.map(|n| n as usize);
    let mut starts = vec![source_start; source.text.len()];
    let mut ends = vec![source_end; source.text.len()];
    if let Some(segments) = &source.text_map {
        for segment in segments {
            let [text_start, text_end] = segment.text_range.map(|n| n as usize);
            let [mapped_start, mapped_end] = segment.source_range.map(|n| n as usize);
            let linear = text_end - text_start == mapped_end - mapped_start;
            for (offset, ch) in source.text[text_start..text_end].char_indices() {
                let from = text_start + offset;
                let to = from + ch.len_utf8();
                let source_from = if linear {
                    mapped_start + offset
                } else {
                    mapped_start
                };
                let source_to = if linear {
                    source_from + ch.len_utf8()
                } else {
                    mapped_end
                };
                for byte in from..to {
                    starts[byte] = source_from;
                    ends[byte] = source_to;
                }
            }
        }
    }
    MappedText {
        text: source.text.clone(),
        starts,
        ends,
        source_start,
        source_end,
        host: host.clone(),
    }
}

fn variable_decl(
    draft: &mut FileDraft,
    source: &EmbeddedRegion,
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
        span: draft.host.span(name_start, name_end),
        extent: draft.host.span(extent_start, extent_end),
    });
}

/// A name an author declares that holds no expression: a params key of a
/// rule or an attribute, or the field of an attribute. Reads of `params.<key>`
/// resolve to the first.
fn declare_name(
    draft: &mut FileDraft,
    file: &EmbeddedFile,
    source: &EmbeddedRegion,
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
    let document = source_document(&source.context, &file.file.path, &source.node_pointer);
    let id = SymbolId::new(&draft.module, &[&document, &source.id], &name, kind);
    draft.variables.push(VariableDecl {
        doc_id: document,
        scope: String::new(),
        name,
        kind,
        id,
        span: draft.host.span(name_start, name_end),
        extent: draft.host.span(extent_start, extent_end),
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

fn source_document(context: &serde_json::Value, path: &std::path::Path, pointer: &str) -> String {
    if let Some(document) = metadata_string_opt(context, "document") {
        return document;
    }
    if let Some(identity) = context.get("identity") {
        return identity_document(identity);
    }
    format!("{}:{pointer}", path.display())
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

fn source_name(source: &EmbeddedRegion) -> String {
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
        declare(
            fragment,
            Node::Module(draft.module.clone()),
            variable.symbol(&draft.file),
        );
    }
}

fn index_snippets(
    env: &Env,
    analysis: &mut Analysis<'_>,
    fragment: &mut Fragment,
    draft: &FileDraft,
    output: &mut Output,
) {
    for snippet in &draft.snippets {
        if snippet.declared {
            declare(
                fragment,
                Node::Module(draft.module.clone()),
                snippet.symbol(&draft.file),
            );
        }
        match env.compile(&snippet.source.text) {
            Ok(program) => {
                let (summary, edges) = analysis.run(
                    &program,
                    &snippet.source,
                    &snippet.id,
                    (&snippet.doc_id, &snippet.scope),
                );
                if snippet.summarized {
                    fragment.functions.push(summary);
                }
                fragment.edges.extend(edges);
            }
            Err(error) => {
                let at = snippet.source.span(0, snippet.source.text.len()).start;
                output.incomplete.push(Incomplete {
                    path: Some(draft.file.path.clone()),
                    provider: None,
                    reason: format!(
                        "CEL expression at {}:{} does not parse: {error}",
                        at.line, at.col
                    ),
                });
            }
        }
    }
}

fn declare(fragment: &mut Fragment, from: Node, (symbol, place): (Symbol, Place)) {
    fragment.edges.push(Edge {
        kind: EdgeKind::Contains,
        from,
        to: Target::Path(symbol.id.as_str().to_owned()),
        resolution: Resolution::Syntactic,
        site: Some(place.span),
        when: Default::default(),
    });
    fragment.symbols.push(symbol);
    fragment.places.push(place);
}

#[cfg(test)]
mod tests;
