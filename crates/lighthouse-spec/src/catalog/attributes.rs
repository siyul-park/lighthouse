//! The attributes of a catalog: what each reads, the rules the set holds to
//! (fields, cycles), and which attributes each decision reads.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use crate::{
    Anchor, Attribute, AttributeRef, AttributeSubject, AttributeUse, Decision, Env, Error,
    FieldRead, FixKind, Pack, Select, TemplatePart, field_reads, parse_template,
};

/// The fields the blocks of `attribute` read, `fields` being those of the
/// attributes of the layer.
pub(super) fn reads_of_attribute(
    cel: &Env,
    attribute: &Attribute,
    fields: &BTreeSet<String>,
) -> Result<Attribute, Error> {
    let sources = attribute.values().flat_map(|(_, v)| v.sources());
    let found = reads(cel, attribute.id(), sources, fields)?;
    Ok(attribute.clone().with_reads(found.into_iter().collect()))
}

/// `decision` with what its expressions read of nodes, `fields` being those
/// of the attributes of the layer.
pub(super) fn reads_of_decision(
    cel: &Env,
    decision: Decision,
    fields: &BTreeSet<String>,
) -> Result<Decision, Error> {
    let id = decision.id();
    let mut sources: Vec<String> = Vec::new();
    let check = decision.cel_check();
    if let Some(check) = &check {
        sources.push(check.condition.clone());
        sources.extend(check.variables.iter().map(|v| v.expression.clone()));
        sources.extend(check.evidence.values().cloned());
        if let Some(at) = &check.at {
            sources.extend(
                [&at.symbol, &at.line, &at.end_line]
                    .into_iter()
                    .flatten()
                    .cloned(),
            );
        }
        if let Some(identity) = &check.identity {
            sources.push(identity.subject.clone());
            sources.extend(identity.snippet.clone());
        }
        sources.extend(check.abstain.clone());
        let message = parse_template(&check.message)
            .map_err(|e| Error::invalid(id, format!("message: {e}")))?;
        sources.extend(message.into_iter().filter_map(|part| match part {
            TemplatePart::Hole(source) => Some(source),
            TemplatePart::Text(_) => None,
        }));
    }
    if let Some(FixKind::Cel { edits, .. }) = decision.fix.as_ref().map(|f| &f.kind) {
        sources.push(edits.clone());
    }
    let select = check
        .as_ref()
        .and_then(|check| check.selects(decision.scope.subject))
        .or_else(|| Select::of(decision.scope.subject))
        .and_then(AttributeSubject::of);
    let found = reads(cel, id, sources.iter().map(String::as_str), fields)?;
    let uses = AttributeUse {
        reads: found.into_iter().collect(),
        select,
        ..AttributeUse::default()
    };
    drop(check);
    Ok(decision.with_attribute_use(uses))
}

/// The rules the attributes hold to together, each one's direct reads, and for
/// each decision the attributes it reads.
pub(super) fn settle(packs: &mut [Pack], attributes: &mut [Attribute]) -> Result<(), Error> {
    let mut ids = BTreeSet::new();
    for attribute in attributes.iter() {
        if !ids.insert(attribute.id()) {
            return Err(Error::invalid(attribute.id(), "defined twice"));
        }
    }
    fields(attributes)?;
    let own: Vec<Vec<AttributeRef>> = attributes
        .iter()
        .map(|a| refs(a.read_fields(), Some(a.subject), attributes))
        .collect();
    for (attribute, refs) in attributes.iter_mut().zip(own) {
        attribute.set_refs(refs);
    }
    let attributes: &[Attribute] = attributes;
    let graph: BTreeMap<&str, Vec<&str>> = attributes
        .iter()
        .map(|a| (a.id(), a.refs().iter().map(|r| r.id.as_str()).collect()))
        .collect();
    cycles(&graph)?;
    let by_id: BTreeMap<&str, &Attribute> = attributes.iter().map(|a| (a.id(), a)).collect();
    for decision in packs
        .iter_mut()
        .flat_map(|p| &mut p.sections)
        .flat_map(|s| &mut s.decisions)
    {
        let uses = decision.attribute_use();
        let direct = refs(&uses.reads, uses.select, attributes);
        let closure = closure(&direct, &graph);
        let mut settled = uses.clone();
        if closure.is_empty() {
            settled.meaning = None;
            settled.revision = None;
        } else {
            let content = |f: fn(&Attribute) -> Value| -> Value {
                Value::Object(
                    closure
                        .iter()
                        .map(|id| ((*id).to_owned(), f(by_id[id])))
                        .collect::<Map<_, _>>(),
                )
            };
            settled.meaning = Some(content(Attribute::meaning_content));
            settled.revision = Some(content(Attribute::revision_content));
        }
        settled.closure = closure.into_iter().map(str::to_owned).collect();
        settled.refs = direct;
        decision.set_attribute_use(settled);
    }
    Ok(())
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
            Anchor::Object => select.is_some_and(|s| attribute.subject.covers(s)),
            Anchor::RequestFile => attribute.subject == AttributeSubject::File,
            // A node of a list the file holds: no file among them.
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

/// The attributes reached from `start` through `graph`, each once, in id order.
fn closure<'a>(start: &[AttributeRef], graph: &BTreeMap<&'a str, Vec<&'a str>>) -> Vec<&'a str> {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let mut stack: Vec<&str> = start.iter().map(|r| r.id.as_str()).collect();
    while let Some(id) = stack.pop() {
        if let Some((&key, next)) = graph.get_key_value(id)
            && seen.insert(key)
        {
            stack.extend(next);
        }
    }
    seen.into_iter().collect()
}

/// An attribute that reads itself, directly or through others, is refused.
fn cycles(graph: &BTreeMap<&str, Vec<&str>>) -> Result<(), Error> {
    for &start in graph.keys() {
        let mut path = vec![start];
        let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
        let mut seen = BTreeSet::new();
        while let Some((at, next)) = stack.pop() {
            let Some(to) = graph.get(at).and_then(|d| d.get(next)) else {
                path.pop();
                continue;
            };
            stack.push((at, next + 1));
            if *to == start {
                path.push(start);
                return Err(Error::invalid(
                    start,
                    format!(
                        "attributes read each other in a circle: {}",
                        path.join(" -> ")
                    ),
                ));
            }
            if seen.insert(*to) {
                path.push(to);
                stack.push((to, 0));
            }
        }
    }
    Ok(())
}
