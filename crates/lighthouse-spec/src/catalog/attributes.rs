//! The attributes of a catalog: what each reads, the rules the set holds to
//! (fields, cycles), and which attributes each rule reads.

use std::collections::{BTreeMap, BTreeSet};

use lighthouse_model::{graph::Graph, ucm::Capability};
use serde_json::{Map, Value};

use crate::schema::{Shape, shape_of};
use crate::{
    Anchor, Attribute, AttributeRef, AttributeSubject, AttributeUse, Check, Env, Error, FieldRead,
    Fix, Pack, Rule, Select, TemplatePart, field_reads, parse_template,
};

/// The expressions a block reads, and what its checks select.
#[derive(Default)]
struct Reading {
    sources: Vec<String>,
    /// What the fix reads, apart from the check's.
    fix_sources: Vec<String>,
    fix_holes: Vec<String>,
    selects: Vec<Option<Select>>,
    /// The attributes of the file its command lines name, as
    /// `{{ request.file.<name> }}`.
    holes: Vec<String>,
}

impl Reading {
    fn add(&mut self, other: &Self) {
        self.sources.extend(other.sources.iter().cloned());
        self.fix_sources.extend(other.fix_sources.iter().cloned());
        self.fix_holes.extend(other.fix_holes.iter().cloned());
        self.selects.extend(other.selects.iter().copied());
        self.holes.extend(other.holes.iter().cloned());
    }

    /// The kind of node the block selects. Of the reading that merges the blocks
    /// of a rule it is the first block's: nothing reads it there, as D3 and
    /// settling run for each block.
    fn node(&self, rule: &Rule) -> Option<AttributeSubject> {
        self.selects
            .first()
            .copied()
            .flatten()
            .or_else(|| Select::of(rule.scope.subject))
            .map(AttributeSubject::node_of)
    }

    /// The kind of node the block selects, when attributes can be its field.
    fn select(&self, rule: &Rule) -> Option<AttributeSubject> {
        self.selects
            .first()
            .copied()
            .flatten()
            .or_else(|| Select::of(rule.scope.subject))
            .and_then(AttributeSubject::of)
    }
}

/// The fields the blocks of `attribute` read, `fields` being those of the
/// attributes of the layer.
pub(super) fn reads_of_attribute(
    cel: &Env,
    attribute: &Attribute,
    fields: &BTreeSet<String>,
) -> Result<Attribute, Error> {
    let mut found = BTreeMap::new();
    for (language, value) in attribute.values() {
        let block = reads(cel, attribute.id(), value.sources(), fields)?;
        found.insert(
            language.unwrap_or("").to_owned(),
            block.into_iter().collect(),
        );
    }
    Ok(attribute.clone().with_reads(found))
}

/// `rule` with what its expressions read of nodes, `fields` being those
/// of the attributes of the layer: in all of its blocks together (what it
/// means), and in each block that judges a language on its own.
pub(super) fn reads_of_rule(
    cel: &Env,
    rule: Rule,
    fields: &BTreeSet<String>,
) -> Result<Rule, Error> {
    let id = rule.id();
    // The block of the rule's own, and of each language that gives a check
    // or a fix: the effective pair the files of that language are run by.
    let mut pairs = vec![(String::new(), rule.check.as_ref(), rule.fix.as_ref())];
    for (language, spec) in &rule.languages {
        if spec.check.is_some() || spec.fix.is_some() {
            pairs.push((
                language.clone(),
                rule.check_in(language),
                rule.fix_in(language),
            ));
        }
    }
    let mut union = Reading::default();
    let mut blocks = BTreeMap::new();
    for (key, check, fix) in &pairs {
        let block = read_block(&rule, check.as_ref().copied(), fix.as_ref().copied())?;
        union.add(&block);
        blocks.insert(key.clone(), block);
    }
    let uses_of = |reading: &Reading| -> Result<AttributeUse, Error> {
        let part = |sources: &[String], holes: &[String]| -> Result<BTreeSet<FieldRead>, Error> {
            let mut found = reads(cel, id, sources.iter().map(String::as_str), fields)?;
            found.extend(
                holes
                    .iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .map(|field| FieldRead {
                        anchor: Anchor::RequestFile,
                        via: Vec::new(),
                        field: field.clone(),
                    }),
            );
            Ok(found)
        };
        let check = part(&reading.sources, &reading.holes)?;
        let fix = part(&reading.fix_sources, &reading.fix_holes)?;
        let holes: BTreeSet<String> = reading
            .holes
            .iter()
            .chain(&reading.fix_holes)
            .cloned()
            .collect();
        let found: BTreeSet<FieldRead> = check.iter().chain(&fix).cloned().collect();
        Ok(AttributeUse {
            holes: holes.into_iter().collect(),
            reads: found.into_iter().collect(),
            check_reads: check.into_iter().collect(),
            fix_reads: fix.into_iter().collect(),
            select: reading.select(&rule),
            node: reading.node(&rule),
            ..AttributeUse::default()
        })
    };
    let mut uses = uses_of(&union)?;
    // A rule whose blocks are all its own has the one block.
    if pairs.len() > 1 {
        for (key, block) in &blocks {
            uses.blocks.insert(key.clone(), uses_of(block)?);
        }
    }
    Ok(rule.with_attribute_use(uses))
}

/// The rules the attributes hold to together, each one's direct reads, and for
/// each rule the attributes it reads.
pub(super) fn settle(
    packs: &mut [Pack],
    attributes: &mut [Attribute],
    natives: &[crate::Native],
    reads_known: bool,
) -> Result<(), Error> {
    let mut ids = BTreeSet::new();
    for attribute in attributes.iter() {
        if !ids.insert(attribute.id()) {
            return Err(Error::invalid(attribute.id(), "defined twice"));
        }
    }
    fields(attributes)?;
    clashes(attributes, natives)?;
    if reads_known {
        declared(packs, attributes, natives)?;
    }
    let own: Vec<BTreeMap<String, Vec<AttributeRef>>> = attributes
        .iter()
        .map(|a| {
            a.read_fields()
                .map(|(language, reads)| {
                    (
                        language.to_owned(),
                        refs(reads, Some(a.subject), attributes),
                    )
                })
                .collect()
        })
        .collect();
    for (attribute, refs) in attributes.iter_mut().zip(own) {
        attribute.set_refs(refs);
    }
    let attributes: &[Attribute] = attributes;
    let by_id: BTreeMap<&str, &Attribute> = attributes.iter().map(|a| (a.id(), a)).collect();
    let linked: BTreeMap<&str, Vec<&str>> = attributes
        .iter()
        .map(|a| (a.id(), a.linked().into_iter().collect()))
        .collect();
    cycles(&linked)?;
    // The blocks of a language, and the attributes' own for the others.
    let mut languages: BTreeSet<&str> = attributes.iter().flat_map(Attribute::blocks).collect();
    languages.insert("");
    for rule in packs
        .iter_mut()
        .flat_map(|p| &mut p.sections)
        .flat_map(|s| &mut s.rules)
    {
        let context = (&by_id, attributes, &languages);
        // What the rule means is what its blocks read together, each
        // resolved against what that block selects.
        let uses = rule.attribute_use();
        let direct: BTreeMap<String, AttributeRef> = if uses.blocks.is_empty() {
            refs(&uses.reads, uses.select, attributes)
        } else {
            uses.blocks
                .values()
                .flat_map(|block| refs(&block.reads, block.select, attributes))
                .collect::<Vec<_>>()
        }
        .into_iter()
        .map(|r| (r.id.clone(), r))
        .collect();
        let mut settled = settle_use(uses, direct.into_values().collect(), context);
        for (key, block) in &uses.blocks {
            let direct = refs(&block.reads, block.select, attributes);
            let mut one = settle_use(block, direct, context);
            let read = read_natives(block, &one.closure, None, &by_id, natives);
            one.natives = native_versions(&read);
            one.capabilities =
                capabilities_of(block, &block.check_reads, &by_id, natives, attributes, None);
            one.fix_capabilities =
                capabilities_of(block, &block.fix_reads, &by_id, natives, attributes, None);
            require_in(&mut one, block, context, natives);
            settled.blocks.insert(key.clone(), one);
        }
        if uses.blocks.is_empty() {
            let read = read_natives(uses, &settled.closure, None, &by_id, natives);
            settled.natives = native_versions(&read);
            settled.capabilities =
                capabilities_of(uses, &uses.check_reads, &by_id, natives, attributes, None);
            settled.fix_capabilities =
                capabilities_of(uses, &uses.fix_reads, &by_id, natives, attributes, None);
        } else {
            settled.natives = settled
                .blocks
                .values()
                .flat_map(|b| b.natives.iter().cloned())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            settled.capabilities = settled
                .blocks
                .values()
                .flat_map(|b| b.capabilities.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            settled.fix_capabilities = settled
                .blocks
                .values()
                .flat_map(|b| b.fix_capabilities.iter().copied())
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
        }
        require_in(&mut settled, uses, context, natives);
        rule.set_attribute_use(settled);
    }
    Ok(())
}

fn read_block(rule: &Rule, check: Option<&Check>, fix: Option<&Fix>) -> Result<Reading, Error> {
    let mut reading = Reading::default();
    if let Some(check) = check.and_then(|check| rule.cel_of(check)) {
        let source = |s: &str| s.to_owned();
        reading.sources.extend(
            check
                .expressions()
                .map(|(_, expression)| source(expression)),
        );
        reading
            .sources
            .extend(check.variables.iter().map(|v| v.expression.clone()));
        let message = parse_template(&check.message)
            .map_err(|e| Error::invalid(rule.id(), format!("message: {e}")))?;
        reading
            .sources
            .extend(message.into_iter().filter_map(|part| match part {
                TemplatePart::Hole(source) => Some(source),
                TemplatePart::Text(_) => None,
            }));
        reading.selects.push(check.selects(rule.scope.subject));
    }
    if let Some(fix) = fix {
        reading
            .fix_sources
            .extend(fix.kind.block().sources().into_iter().map(str::to_owned));
    }
    let holes = |program: &crate::Program| -> Vec<String> {
        program
            .command
            .iter()
            .chain(&program.batch)
            .filter_map(|arg| crate::file_attribute(arg))
            .map(str::to_owned)
            .collect()
    };
    if let Some(program) = check.and_then(|check| check.kind.block().program()) {
        reading.holes.extend(holes(program));
    }
    if let Some(program) = fix.and_then(|fix| fix.kind.block().program()) {
        reading.fix_holes.extend(holes(program));
    }
    Ok(reading)
}

/// `uses` with the attributes it reads settled: the ones read directly, those
/// they read in their turn, and how each computes in every language.
fn settle_use(
    uses: &AttributeUse,
    direct: Vec<AttributeRef>,
    (by_id, _, languages): (&BTreeMap<&str, &Attribute>, &[Attribute], &BTreeSet<&str>),
) -> AttributeUse {
    let mut settled = uses.clone();
    settled.blocks.clear();
    settled.closures.clear();
    settled.revisions.clear();
    settled.closure = closure(&direct, |id| {
        by_id[id].linked().into_iter().map(str::to_owned).collect()
    });
    if settled.closure.is_empty() {
        settled.meaning = None;
        settled.revision = None;
    } else {
        let content = |ids: &[String], f: &dyn Fn(&Attribute) -> Value| -> Value {
            Value::Object(
                ids.iter()
                    .map(|id| (id.clone(), f(by_id[id.as_str()])))
                    .collect::<Map<_, _>>(),
            )
        };
        let meaning: Map<String, Value> = settled
            .closure
            .iter()
            .filter_map(|id| Some((id.clone(), by_id[id.as_str()].meaning_content()?)))
            .collect();
        settled.meaning = (!meaning.is_empty()).then_some(Value::Object(meaning));
        settled.revision = Some(content(&settled.closure, &Attribute::revision_content));
        for language in languages {
            let reached = closure(&direct, |id| {
                by_id[id]
                    .refs_in(language)
                    .iter()
                    .map(|r| r.id.clone())
                    .collect()
            });
            let revision = content(&reached, &|a| a.revision_in(language));
            settled.closures.insert((*language).to_owned(), reached);
            settled.revisions.insert((*language).to_owned(), revision);
        }
    }
    settled.refs = direct;
    settled
}

/// The fields `sources` of `id` read of nodes, an expression that does not
/// compile being an error.
fn reads<'a>(
    cel: &Env,
    id: &str,
    sources: impl IntoIterator<Item = &'a str>,
    fields: &BTreeSet<String>,
) -> Result<BTreeSet<FieldRead>, Error> {
    let mut found = BTreeSet::new();
    for source in sources {
        let program = cel
            .compile_shared(source)
            .map_err(|e| Error::invalid(id, format!("`{source}` does not compile: {e}")))?;
        found.extend(field_reads(&program, fields));
    }
    Ok(found)
}

/// The attributes the `reads` name, as seen from a node of `select`.
fn refs(
    reads: &[FieldRead],
    select: Option<AttributeSubject>,
    attributes: &[Attribute],
) -> Vec<AttributeRef> {
    let found: BTreeMap<&str, &Attribute> = attributes
        .iter()
        .filter(|a| reads.iter().any(|r| names(r, select, a)))
        .map(|a| (a.id(), a))
        .collect();
    found
        .into_values()
        .map(|a| AttributeRef {
            id: a.id().to_owned(),
            field: a.field.clone(),
            subject: a.subject,
        })
        .collect()
}

/// Whether the read names `attribute`: its field, from a node it is a field of.
fn names(read: &FieldRead, select: Option<AttributeSubject>, attribute: &Attribute) -> bool {
    attribute.field == read.field
        && match read.anchor {
            // A node reached from another one, or of a list the file holds: no
            // file among them.
            _ if !read.via.is_empty() => attribute.subject != AttributeSubject::File,
            Anchor::Object => select.is_some_and(|s| attribute.subject.covers(s)),
            Anchor::RequestFile => attribute.subject == AttributeSubject::File,
            Anchor::RequestModule => attribute.subject == AttributeSubject::Module,
            Anchor::Other => attribute.subject != AttributeSubject::File,
        }
}

/// No two attributes that are fields of one node share a field.
fn fields(attributes: &[Attribute]) -> Result<(), Error> {
    for (at, a) in attributes.iter().enumerate() {
        for b in &attributes[at + 1..] {
            if a.field == b.field && (a.subject.covers(b.subject) || b.subject.covers(a.subject)) {
                return Err(Error::invalid(
                    b.id(),
                    format!(
                        "field `{}` of `{}` is already a field of `{}`",
                        b.field,
                        b.subject.name(),
                        a.id()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The attributes reached from `start` through `next`, each once, in id order.
fn closure(start: &[AttributeRef], next: impl Fn(&str) -> Vec<String>) -> Vec<String> {
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = start.iter().map(|r| r.id.clone()).collect();
    while let Some(id) = stack.pop() {
        if !seen.contains(&id) {
            stack.extend(next(&id));
            seen.insert(id);
        }
    }
    seen.into_iter().collect()
}

/// An attribute that reads itself, directly or through others, is refused.
fn cycles(linked: &BTreeMap<&str, Vec<&str>>) -> Result<(), Error> {
    if let Some((id, _)) = linked.iter().find(|(id, reads)| reads.contains(id)) {
        return Err(Error::invalid(id, "the attribute reads itself"));
    }
    let ids: Vec<&str> = linked.keys().copied().collect();
    let at = |id: &str| u32::try_from(ids.binary_search(&id).ok()?).ok();
    let graph = Graph::new(
        ids.len(),
        linked.iter().flat_map(|(from, reads)| {
            reads
                .iter()
                .filter_map(move |to| Some((at(from)?, at(to)?)))
        }),
    );
    match graph.cycles().first() {
        Some(circle) => {
            let names: Vec<&str> = circle.iter().map(|&node| ids[node as usize]).collect();
            Err(Error::invalid(
                names[0],
                format!(
                    "attributes read each other in a circle: {}",
                    names.join(", ")
                ),
            ))
        }
        None => Ok(()),
    }
}

/// No attribute shares a field with a native of a node it is a field of, and
/// no two natives share one.
fn clashes(attributes: &[Attribute], natives: &[crate::Native]) -> Result<(), Error> {
    for (at, a) in natives.iter().enumerate() {
        for b in &natives[at + 1..] {
            if a.field == b.field && (a.subject.covers(b.subject) || b.subject.covers(a.subject)) {
                return Err(Error::invalid(
                    &format!("{}.{}", b.subject.name(), b.field),
                    format!(
                        "native defined twice: `{}` of `{}` and `{}`",
                        a.field,
                        a.subject.name(),
                        b.subject.name()
                    ),
                ));
            }
        }
    }
    for attribute in attributes {
        if let Some(native) = natives.iter().find(|n| {
            n.field == attribute.field
                && (n.subject.covers(attribute.subject) || attribute.subject.covers(n.subject))
        }) {
            return Err(Error::invalid(
                attribute.id(),
                format!(
                    "field `{}` of `{}` is already a native of `{}`",
                    attribute.field,
                    attribute.subject.name(),
                    native.subject.name()
                ),
            ));
        }
    }
    Ok(())
}

/// Every field a rule or an attribute reads of a node is a field of it: a
/// native, or an attribute. What is read of a list's member or of a bound
/// name is no read of a node of known kind, nor is what is read of a field's
/// value.
fn declared(
    packs: &[Pack],
    attributes: &[Attribute],
    natives: &[crate::Native],
) -> Result<(), Error> {
    if natives.is_empty() {
        return Ok(());
    }
    let defined = |subject: AttributeSubject, field: &str| {
        natives
            .iter()
            .any(|n| n.field == field && n.subject.covers(subject))
            || attributes
                .iter()
                .any(|a| a.field == field && a.subject.covers(subject))
    };
    let mut problems = BTreeSet::new();
    let mut check = |id: &str, reads: &[FieldRead], node: Option<AttributeSubject>| {
        for read in reads {
            let Some(start) = (match read.anchor {
                Anchor::Object => node,
                Anchor::RequestFile => Some(AttributeSubject::File),
                Anchor::RequestModule => Some(AttributeSubject::Module),
                Anchor::Other => None,
            }) else {
                continue;
            };
            let problem = match walk(start, &read.via, natives) {
                Shape::Node(subject) if !defined(subject, &read.field) => Some(format!(
                    "reads `{}`, which no native or attribute defines for `{}`",
                    read.field,
                    subject.name()
                )),
                Shape::Fields(schema, label)
                    if schema.get("additionalProperties") != Some(&Value::Bool(true))
                        && !schema["properties"]
                            .as_object()
                            .is_some_and(|p| p.contains_key(&read.field)) =>
                {
                    Some(format!(
                        "field `{}` of `{label}` is not declared",
                        read.field
                    ))
                }
                _ => None,
            };
            problems.extend(problem.map(|problem| format!("{id}: {problem}")));
        }
    };
    let mut unwritten = BTreeSet::new();
    for rule in packs
        .iter()
        .flat_map(|p| &p.sections)
        .flat_map(|s| &s.rules)
    {
        let uses = rule.attribute_use();
        if uses.blocks.is_empty() {
            check(rule.id(), &uses.reads, uses.node);
        }
        for block in uses.blocks.values() {
            check(rule.id(), &block.reads, block.node);
        }
        // What a command line names of the file is a value a provider or the
        // host states, as text.
        for hole in std::iter::once(uses)
            .chain(uses.blocks.values())
            .flat_map(AttributeUse::holes)
        {
            let text = natives.iter().any(|n| {
                n.field == *hole
                    && n.subject == AttributeSubject::File
                    && n.schema.get("type").and_then(Value::as_str) == Some("string")
            });
            if !text {
                unwritten.insert(format!(
                    "{}: `{{{{ request.file.{hole} }}}}` names no native of a file whose value is text",
                    rule.id()
                ));
            }
        }
    }
    for attribute in attributes {
        for (_, reads) in attribute.read_fields() {
            check(attribute.id(), reads, Some(attribute.subject));
        }
    }
    problems.extend(unwritten);
    if problems.is_empty() {
        return Ok(());
    }
    Err(Error::invalid(
        "attributes",
        problems.into_iter().collect::<Vec<_>>().join("; "),
    ))
}

/// The shape of the value `start` has after the natives `via`, one read of the
/// one before (a list of nodes stands for any one of them).
fn walk<'a>(start: AttributeSubject, via: &[String], natives: &'a [crate::Native]) -> Shape<'a> {
    via.iter()
        .fold(Shape::Node(start), |shape, name| match shape {
            Shape::Node(subject) => natives
                .iter()
                .find(|n| n.field == *name && n.subject.covers(subject))
                .map_or(Shape::Unknown, |n| {
                    shape_of(&n.schema, format!("{}.{name}", subject.name()))
                }),
            Shape::Fields(schema, label) => schema["properties"]
                .get(name)
                .map_or(Shape::Unknown, |property| {
                    shape_of(property, format!("{label}.{name}"))
                }),
            Shape::Unknown => Shape::Unknown,
        })
}

/// The natives a block reads, directly and through the attributes of its
/// `closure`.
fn read_natives<'a>(
    block: &AttributeUse,
    closure: &[String],
    language: Option<&str>,
    by_id: &BTreeMap<&str, &Attribute>,
    natives: &'a [crate::Native],
) -> Vec<&'a crate::Native> {
    let mut found: Vec<&crate::Native> = Vec::new();
    let mut add = |reads: &[FieldRead], node: Option<AttributeSubject>| {
        for read in reads {
            let start = match read.anchor {
                Anchor::Object => node,
                Anchor::RequestFile => Some(AttributeSubject::File),
                Anchor::RequestModule => Some(AttributeSubject::Module),
                Anchor::Other => None,
            };
            let Some(Shape::Node(subject)) = start.map(|s| walk(s, &read.via, natives)) else {
                continue;
            };
            if let Some(native) = natives
                .iter()
                .find(|n| n.field == read.field && n.subject.covers(subject))
                && !found.contains(&native)
            {
                found.push(native);
            }
        }
    };
    add(&block.reads, block.node);
    for attribute in closure.iter().filter_map(|id| by_id.get(id.as_str())) {
        for (own, reads) in attribute.read_fields() {
            if language.is_none_or(|language| own == attribute.block_in(language)) {
                add(reads, Some(attribute.subject));
            }
        }
    }
    found
}

/// What a provider must be able to do for the natives that `reads` of a block
/// name, directly or through the attributes they read, to exist: of `language`
/// only the blocks that compute those attributes there, else any block.
fn capabilities_of(
    block: &AttributeUse,
    reads: &[FieldRead],
    by_id: &BTreeMap<&str, &Attribute>,
    natives: &[crate::Native],
    attributes: &[Attribute],
    language: Option<&str>,
) -> Vec<Capability> {
    let part = AttributeUse {
        reads: reads.to_vec(),
        ..block.clone()
    };
    let direct = refs(reads, block.select, attributes);
    let reached = closure(&direct, |id| match language {
        Some(language) => by_id[id]
            .refs_in(language)
            .iter()
            .map(|r| r.id.clone())
            .collect(),
        None => by_id[id].linked().into_iter().map(str::to_owned).collect(),
    });
    native_capabilities(&read_natives(&part, &reached, language, by_id, natives))
}

/// Sets what the provider of each language must be able to do for the natives
/// of `block`, when an attribute it reads reads others in another language.
fn require_in(
    settled: &mut AttributeUse,
    block: &AttributeUse,
    context: (&BTreeMap<&str, &Attribute>, &[Attribute], &BTreeSet<&str>),
    natives: &[crate::Native],
) {
    if settled.closure.is_empty() {
        return;
    }
    let (by_id, attributes, languages) = context;
    for language in languages {
        let needs = |reads: &[FieldRead]| {
            capabilities_of(block, reads, by_id, natives, attributes, Some(language))
        };
        let needed = (needs(&block.check_reads), needs(&block.fix_reads));
        settled.needed_in.insert((*language).to_owned(), needed);
    }
}

/// The natives a block reads, as `<subject>.<field>` with their versions.
fn native_versions(read: &[&crate::Native]) -> Vec<(String, u32)> {
    read.iter()
        .map(|n| (format!("{}.{}", n.subject.name(), n.field), n.version))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// What the provider must be able to do for the natives a block reads to
/// exist.
fn native_capabilities(read: &[&crate::Native]) -> Vec<Capability> {
    read.iter()
        .filter_map(|n| n.capability)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}
