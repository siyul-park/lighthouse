//! The only place where wire types become code model (UCM) types.

use std::{
    collections::{BTreeMap, BTreeSet, btree_map::Entry},
    path::{Path, PathBuf},
};

use lighthouse_model::{Incomplete, Span, ucm as core};
use lighthouse_plugin::{Comments, Fragments, Indexed, LanguageManifest, Source, Unit};
use lighthouse_protocol as wire;
use lighthouse_spec::NativeSpec;

use crate::{
    attributes::Attributes,
    comments::settle,
    regions::{self, Host},
};

/// `fn $name` converting a wire enum to the core enum of the same variants.
macro_rules! variants {
    ($($name:ident: $kind:ident { $($variant:ident),+ $(,)? })+) => {$(
        fn $name(kind: wire::$kind) -> core::$kind {
            match kind {
                $(wire::$kind::$variant => core::$kind::$variant,)+
            }
        }
    )+};
}

variants! {
    symbol_kind: SymbolKind {
        Function, Method, Type, Field, Variant, Const, Var, Interface, Test,
    }
    visibility: Visibility { Public, Private, Internal }
    reference_kind: ReferenceKind { Call, Read, Write, Type, Import }
    resolution: Resolution { Semantic, Syntactic, Heuristic, Unresolved }
    flow_kind: FlowKind { If, ElseIf, Else, Switch, Loop, Catch, Jump, Logic, Recursion, Assert }
    event_kind: EventKind { ErrorCompare, ErrorAssert, ErrorFormat }
    then: Then { Return, Break, Continue, Goto, Throw, Call }
    condition: Condition { Value }
}

/// The core manifest of a language a plugin declared in `initialize`.
pub(crate) fn language_manifest(language: &wire::LanguageManifest) -> LanguageManifest {
    let manifest = LanguageManifest {
        id: language.id.clone(),
        aliases: language.aliases.clone(),
        globs: language.globs.clone(),
        ignores: language.ignores.clone(),
        conventions: language.conventions.clone(),
        // A name this host does not know is a capability it cannot use.
        capabilities: language
            .capabilities
            .iter()
            .filter_map(|c| c.parse().ok())
            .collect(),
        fallback: language.fallback,
        priority: language.priority,
        ordered_declarations: language.ordered_declarations,
        units: language.units.clone(),
        comments: Comments::default(),
    };
    manifest.with_comments(language.comments.clone())
}

/// Converts a result against the units that were requested. A unit nobody
/// asked about or a second result for one is dropped with a notice; in a
/// unit, a fragment for a file nobody asked about, a second fragment for one
/// file, and a fragment whose symbols or references belong to another file are
/// dropped with a notice; a requested file without an accepted fragment is
/// incomplete. The `Err` side means the result is malformed.
pub(crate) fn indexed(
    result: wire::IndexResult,
    units: &[Unit],
    required_asts: &BTreeSet<PathBuf>,
    (language, declared, syntax): (&str, &[NativeSpec], &Comments),
) -> Result<Indexed, String> {
    let checks = Attributes::of(declared)?;
    let asked: BTreeMap<&str, (&Unit, Vec<Host>)> = units
        .iter()
        .map(|unit| (unit.id, (unit, regions::hosts(unit))))
        .collect();
    let hosted = hosted(asked.values().flat_map(|(_, hosts)| hosts));
    let mut incomplete: BTreeSet<Incomplete> = result
        .incomplete
        .into_iter()
        .map(|item| incomplete_of(item, &hosted))
        .collect();
    let mut out = Indexed {
        notices: result.notices,
        timings: result
            .timings
            .into_iter()
            .map(|t| (t.phase, std::time::Duration::from_micros(t.micros)))
            .collect(),
        ..Indexed::default()
    };
    let mut answered = BTreeSet::new();
    for unit in result.units {
        let Some((asked, hosts)) = asked.get(unit.id.as_str()) else {
            out.notices
                .push(format!("{}: ignored, the unit was not requested", unit.id));
            continue;
        };
        if !answered.insert(unit.id.clone()) {
            out.notices.push(format!(
                "{}: ignored, the plugin sent a second result for the unit",
                unit.id
            ));
            continue;
        }
        let fragments = unit_of(
            unit,
            (asked, hosts),
            required_asts,
            (language, &checks, syntax),
        )?;
        out.units.push(fragments);
    }
    for unit in units.iter().filter(|unit| !answered.contains(unit.id)) {
        incomplete.extend(
            unit.files
                .iter()
                .map(|source| unanswered(&source.file.path)),
        );
    }
    out.incomplete = incomplete.into_iter().collect();
    Ok(out)
}

fn unanswered(path: &std::path::Path) -> Incomplete {
    Incomplete::new(path.to_owned(), "the plugin returned no usable fragment")
}

/// The host file of each region path.
fn hosted<'a>(hosts: impl IntoIterator<Item = &'a Host<'a>>) -> BTreeMap<String, PathBuf> {
    hosts
        .into_iter()
        .flat_map(|host| {
            let path = &host.source.file.path;
            host.regions
                .iter()
                .map(move |(region, _)| (region.clone(), path.clone()))
        })
        .collect()
}

/// The result of one unit, against the files and regions it was given.
fn unit_of(
    result: wire::UnitResult,
    (asked, hosts): (&Unit, &[Host]),
    required_asts: &BTreeSet<PathBuf>,
    (language, checks, syntax): (&str, &Attributes, &Comments),
) -> Result<Fragments, String> {
    let by_path: BTreeMap<PathBuf, &Source> = asked
        .files
        .iter()
        .filter(|source| source.regions.is_empty())
        .map(|source| (source.file.path.clone(), source))
        .collect();
    let requested: BTreeSet<PathBuf> = by_path
        .keys()
        .cloned()
        .chain(
            hosts
                .iter()
                .flat_map(|host| &host.regions)
                .map(|(path, _)| PathBuf::from(path)),
        )
        .collect();
    let hosted = hosted(hosts);
    let mut notices = result.notices;
    let mut incomplete: BTreeSet<Incomplete> = result
        .incomplete
        .into_iter()
        .map(|item| incomplete_of(item, &hosted))
        .collect();
    let mut out = Fragments {
        id: result.id,
        api: result.api,
        imports: result.imports,
        reads: result.reads,
        ..Fragments::default()
    };
    source_records(
        result.sources,
        &by_path,
        (&mut out.sources, &mut notices),
        &mut incomplete,
        required_asts,
    );
    // How a notice names a file: a region by its host and line, since no disk
    // has the path it goes by.
    let named = |path: &Path| {
        hosts
            .iter()
            .flat_map(|host| host.regions.iter().map(move |region| (host, region)))
            .find(|(_, (at, _))| Path::new(at) == path)
            .map_or_else(
                || path.display().to_string(),
                |(host, (_, region))| host.label(region),
            )
    };
    let mut offered = BTreeMap::new();
    for fragment in result.fragments {
        let path = PathBuf::from(&fragment.file.path);
        if !requested.contains(&path) {
            notices.push(format!(
                "{}: ignored, the file was not requested",
                path.display()
            ));
        } else {
            match offered.entry(path) {
                Entry::Occupied(entry) => notices.push(format!(
                    "{}: ignored, the plugin sent a second fragment",
                    named(entry.key())
                )),
                Entry::Vacant(entry) => {
                    let held =
                        belongs(&fragment).and_then(|()| checks.check(&fragment.file.attributes));
                    if let Err(why) = &held {
                        notices.push(format!("{}: fragment dropped, {why}", named(entry.key())));
                    }
                    entry.insert(held.is_ok().then_some(fragment));
                }
            }
        }
    }
    let mut answer = |path: &Path| offered.remove(path).flatten();
    let unsettled = |path: &Path, why| {
        Incomplete::new(path.to_owned(), format!("the {language} provider {why}"))
    };
    for (path, source) in &by_path {
        let Some(mut fragment) = answer(path) else {
            incomplete.insert(unanswered(path));
            continue;
        };
        let comments = match settle(path, (source.text, "the text"), syntax, &mut fragment) {
            Ok(comments) => comments,
            Err(why) => {
                incomplete.insert(unsettled(path, why));
                continue;
            }
        };
        let attributes = fragment.file.attributes.clone();
        let (stem, syntactic) = (fragment.file.stem.clone(), fragment.file.syntactic);
        methods(&fragment, &mut out.methods)?;
        let mut converted = fragment_of(fragment, comments)?;
        converted.files = vec![core::File {
            attributes,
            stem,
            syntactic,
            ..source.file.clone()
        }];
        out.fragments.push(converted);
    }
    for host in hosts {
        let mut answered = Vec::new();
        for (path, region) in &host.regions {
            let Some(mut fragment) = answer(Path::new(path)) else {
                incomplete.insert(unanswered(&host.source.file.path));
                continue;
            };
            let within = format!("the region {}", host.label(region));
            let placed = settle(
                &host.source.file.path,
                (&region.text, &within),
                syntax,
                &mut fragment,
            )
            .and_then(|comments| host.place(region, fragment, comments));
            match placed {
                Ok(placed) => answered.push(placed),
                Err(why) => {
                    incomplete.insert(unsettled(&host.source.file.path, why));
                }
            }
        }
        if !answered.is_empty() {
            out.fragments.push(merged(
                host.source.file,
                answered,
                &mut out.methods,
                &mut notices,
            )?);
        }
    }
    out.fragments
        .sort_by(|a, b| a.files[0].path.cmp(&b.files[0].path));
    out.notices = notices;
    out.incomplete = incomplete.into_iter().collect();
    Ok(out)
}

/// The one fragment of a host file, of those of its regions in source order.
/// An attribute of the file is the one the regions that state it agree on.
fn merged(
    host: &core::File,
    regions: Vec<(wire::Fragment, Vec<core::Comment>)>,
    found: &mut core::Methods,
    notices: &mut Vec<String>,
) -> Result<core::Fragment, String> {
    let mut attributes = BTreeMap::new();
    let mut differ = BTreeSet::new();
    let mut whole = core::Fragment::default();
    for (fragment, comments) in regions {
        for (name, value) in &fragment.file.attributes {
            let stated = attributes
                .entry(name.clone())
                .or_insert_with(|| value.clone());
            if stated != value {
                differ.insert(name.clone());
            }
        }
        methods(&fragment, found)?;
        let part = fragment_of(fragment, comments)?;
        whole.modules.extend(part.modules);
        whole.symbols.extend(part.symbols);
        whole.places.extend(part.places);
        whole.references.extend(part.references);
        whole.functions.extend(part.functions);
        whole.comments.extend(part.comments);
    }
    for name in differ {
        attributes.remove(&name);
        notices.push(format!(
            "{}: its regions state different `{name}`; the file has none of its own",
            host.path.display()
        ));
    }
    whole.files = vec![core::File {
        attributes,
        ..host.clone()
    }];
    Ok(whole)
}

fn source_records(
    sources: Vec<wire::Source>,
    by_path: &BTreeMap<PathBuf, &Source>,
    (kept, notices): (&mut Vec<wire::Source>, &mut Vec<String>),
    incomplete: &mut BTreeSet<Incomplete>,
    required: &BTreeSet<PathBuf>,
) {
    let mut seen = BTreeSet::new();
    let mut seen_paths = BTreeSet::new();
    for source_ast in sources {
        let path = PathBuf::from(&source_ast.path);
        let Some(source) = by_path.get(&path) else {
            notices.push(format!(
                "{}: ignored source AST, the file was not requested",
                path.display()
            ));
            continue;
        };
        if !seen.insert(path.clone()) {
            kept.retain(|previous| previous.path != source_ast.path);
            incomplete.insert(Incomplete::new(
                path.clone(),
                "duplicate source AST record for one physical file",
            ));
            continue;
        }
        seen_paths.insert(path.clone());
        if let Err(reason) = source_ast.validate(source.text) {
            incomplete.insert(Incomplete::new(
                path.clone(),
                format!("invalid source AST: {reason}"),
            ));
            continue;
        }
        kept.push(source_ast);
    }
    for path in required {
        if by_path.contains_key(path) && !seen_paths.contains(path) {
            incomplete.insert(Incomplete::new(
                path.clone(),
                "provider did not return a requested source AST",
            ));
        }
    }
}

/// Checks that a fragment describes only its own file: symbols are declared in
/// it, and references start at a module or symbol it declares (or at the owner of
/// a symbol it declares, which may live in another file of the same module).
fn belongs(f: &wire::Fragment) -> Result<(), String> {
    if let Some(s) = f.symbols.iter().find(|s| s.file != f.file.path) {
        return Err(format!("symbol `{}` is declared in `{}`", s.id, s.file));
    }
    let mut starts: BTreeSet<&str> = BTreeSet::new();
    starts.extend(f.symbols.iter().map(|s| s.id.as_str()));
    starts.extend(f.symbols.iter().filter_map(|s| s.owner.as_deref()));
    let modules: BTreeSet<&str> = f.modules.iter().map(|m| m.path.as_str()).collect();
    for holder in &f.references {
        let ok = match &holder.from {
            wire::Node::Symbol(id) => starts.contains(id.as_str()),
            wire::Node::Module(path) => modules.contains(path.as_str()),
        };
        if !ok {
            return Err(format!(
                "a reference starts at `{:?}`, which the file does not declare",
                holder.from
            ));
        }
    }
    Ok(())
}

/// A gap a provider states; one of a region is one of its host file.
fn incomplete_of(item: wire::Incomplete, hosted: &BTreeMap<String, PathBuf>) -> Incomplete {
    Incomplete::new(
        item.path.map(|path| match hosted.get(&path) {
            Some(host) => host.clone(),
            None => PathBuf::from(path),
        }),
        item.reason,
    )
}

fn fragment_of(f: wire::Fragment, comments: Vec<core::Comment>) -> Result<core::Fragment, String> {
    let mut symbols = Vec::new();
    let mut places = Vec::new();
    for wired in f.symbols {
        let (symbol, place) = symbol(wired)?;
        symbols.push(symbol);
        places.push(place);
    }
    let functions = f
        .functions
        .into_iter()
        .map(function)
        .collect::<Result<Vec<_>, _>>()?;
    for (summary, implementation) in &functions {
        if let Some(symbol) = symbols.iter_mut().find(|s| s.id == summary.symbol) {
            symbol.implementation = *implementation;
        }
    }
    Ok(core::Fragment {
        files: Vec::new(),
        modules: f.modules.into_iter().map(module).collect(),
        symbols,
        places,
        references: f
            .references
            .into_iter()
            .map(references)
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .flatten()
            .collect(),
        functions: functions.into_iter().map(|(summary, _)| summary).collect(),
        comments,
    })
}

/// Adds what a fragment says of the method sets of its types and interfaces to
/// the unit's.
fn methods(f: &wire::Fragment, out: &mut core::Methods) -> Result<(), String> {
    let at = |s: &wire::Symbol| core::At {
        file: s.file.clone(),
        line: s.span.start.line,
        col: s.span.start.col,
    };
    for s in &f.symbols {
        if !s.provides.is_empty() {
            out.types.push(core::Provided {
                symbol: id(s.id.clone())?,
                at: at(s),
                keys: s.provides.clone(),
            });
        }
        if !s.requires.is_empty() {
            out.interfaces.push(core::Required {
                symbol: id(s.id.clone())?,
                at: at(s),
                keys: s.requires.clone(),
                implementable: s.implementable,
            });
        }
    }
    for pending in f
        .functions
        .iter()
        .filter_map(|f| f.pending.as_ref().map(|p| (&f.symbol, p)))
    {
        out.pending.push(core::Pending {
            method: id(pending.0.clone())?,
            key: pending.1.key.clone(),
            carriers: pending
                .1
                .carriers
                .iter()
                .cloned()
                .map(id)
                .collect::<Result<_, _>>()?,
        });
    }
    Ok(())
}

fn module(m: wire::Module) -> core::Module {
    core::Module {
        path: m.path,
        name: m.name,
        test_of: m.test_of,
        language: None,
        example: false,
    }
}

fn id(raw: String) -> Result<core::SymbolId, String> {
    core::SymbolId::parse(&raw).ok_or_else(|| format!("malformed symbol id `{raw}`"))
}

/// The shape and the place of one wire symbol. The wire carries them in one
/// record; the model keeps them apart so a body edit moves only the place.
fn symbol(s: wire::Symbol) -> Result<(core::Symbol, core::Place), String> {
    let symbol_id = id(s.id)?;
    let place = core::Place {
        symbol: symbol_id.clone(),
        span: s.span,
        extent: s.extent,
        body: s.body.map(|start| Span {
            start,
            end: s.body_end.unwrap_or(s.span.end),
        }),
        doc: s.doc,
    };
    let symbol = core::Symbol {
        id: symbol_id,
        kind: symbol_kind(s.kind),
        visibility: visibility(s.visibility),
        owner: s.owner.map(id).transpose()?,
        file: PathBuf::from(s.file),
        name: s.name,
        optional: s.optional,
        type_ref: s.type_ref.map(type_ref),
        embedded: s.embedded,
        implementation: false,
        implements: s.implements.into_iter().map(core::Target::Path).collect(),
    };
    Ok((symbol, place))
}

fn references(holder: wire::Holder) -> Result<Vec<core::Reference>, String> {
    let from = match holder.from {
        wire::Node::Module(path) => core::Node::Module(path),
        wire::Node::Symbol(raw) => core::Node::Symbol(id(raw)?),
    };
    Ok(holder
        .references
        .into_iter()
        .map(|e| reference(&from, e))
        .collect())
}

fn reference(from: &core::Node, e: wire::Reference) -> core::Reference {
    core::Reference {
        kind: reference_kind(e.kind),
        from: from.clone(),
        to: core::Target::Path(e.to),
        resolution: resolution(e.resolution),
        span: e.span,
        when: match e.when {
            wire::When::Call => core::When::Call,
            wire::When::Load => core::When::Load,
        },
        external: e.external,
        arguments: e
            .arguments
            .into_iter()
            .map(|a| core::Argument {
                constant: a.constant,
                function: a.function,
                parameter: a.parameter,
            })
            .collect(),
    }
}

fn flow(f: wire::Flow) -> core::Flow {
    core::Flow {
        kind: flow_kind(f.kind),
        nesting: f.nesting,
        arms: f.arms,
        operators: f.operators,
        returning: f.returning,
        then: f.then.map(then),
        to: f.to,
        condition: f.condition.map(condition),
    }
}

/// The summary, and whether the function is an implementation, which the model
/// keeps on the symbol.
fn function(f: wire::FunctionSummary) -> Result<(core::FunctionSummary, bool), String> {
    let implementation = f.implementation;
    let summary = core::FunctionSummary {
        symbol: id(f.symbol)?,
        max_nesting: f.max_nesting,
        statements: f.statements,
        top_level: f.top_level,
        params: f.params,
        returns: f.returns,
        tokens: f.tokens,
        flow: f.flow.into_iter().map(flow).collect(),
        forwards_to: f.forwards_to.map(core::Target::Path),
        signature: core::Signature {
            params: f.signature.params.into_iter().map(type_ref).collect(),
            results: f.signature.results.into_iter().map(type_ref).collect(),
        },
        events: f.events.into_iter().map(event).collect(),
        constructs: f.constructs,
    };
    Ok((summary, implementation))
}

fn type_ref(t: wire::TypeRef) -> core::TypeRef {
    core::TypeRef {
        text: t.text,
        symbol: t.symbol,
        exported: t.exported,
    }
}

fn event(e: wire::Event) -> core::Event {
    core::Event {
        kind: event_kind(e.kind),
        span: e.span,
        detail: e.detail,
        operands: e.operands,
        asserts_error: e.asserts_error,
    }
}
