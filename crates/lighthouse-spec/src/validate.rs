//! The rules a catalog holds its rules to, beyond what each kind says of
//! itself: ids, uids, supersession, options, examples, sources.

use lighthouse_model::RunScope;
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};

use crate::{
    Catalog, Check, Env, Error, Example, ExampleKind, Fix, FixScope, OptionType, Program, Rule,
    RuleStatus, Select, catalog::LOCAL_PACK, is_relative, options::KINDS, sources::has_keyword,
};

/// Everything a single layer must satisfy on its own. The rules and attributes
/// of `valid`, which `catalog` holds and were validated before (none for an
/// empty one), are not validated again; what crosses them all is.
pub(crate) fn layer(catalog: &Catalog, cel: &Env, valid: &Catalog) -> Result<(), Error> {
    for pack in catalog.packs() {
        kebab(&pack.id)?;
        for section in &pack.sections {
            kebab(&section.id)?;
        }
    }
    unique(catalog)?;
    // Side by side; the first error in catalog order is the one reported.
    let rules: Vec<_> = added_rules(catalog, valid).collect();
    let found: Vec<_> = rules.par_iter().map(|d| rule(d, cel)).collect();
    found.into_iter().collect::<Result<(), _>>()?;
    attributes(catalog, cel, valid)?;
    lifecycle(catalog, catalog.rules())?;
    sources(catalog)
}

/// What the layers of `merged` must satisfy together, each having satisfied
/// the rest on its own: ids and uids unique across them, and the
/// supersession the rules of `local` declare.
pub(crate) fn overlay(merged: &Catalog, local: &Catalog) -> Result<(), Error> {
    unique(merged)?;
    example_attributes(merged, local.rules())?;
    lifecycle(merged, local.rules())
}

/// One rule of `catalog` with the attributes it reads, as [`layer`] holds
/// them.
pub(crate) fn one(catalog: &Catalog, rule: &Rule, cel: &Env) -> Result<(), Error> {
    self::rule(rule, cel)?;
    let uses = rule.attribute_use();
    let read: BTreeSet<&String> = std::iter::once("")
        .chain(rule.languages.keys().map(String::as_str))
        .flat_map(|language| uses.closure_in(language))
        .collect();
    for attribute in read.into_iter().filter_map(|id| catalog.attribute(id)) {
        attribute_alone(attribute, cel)?;
        attribute_params(attribute)?;
    }
    example_attributes(catalog, std::iter::once(rule))
}

/// The projects of a catalog: every project they extend exists, and none
/// extends itself, however far round.
pub(crate) fn projects(catalog: &Catalog) -> Result<(), Error> {
    let all = catalog.projects();
    for name in all.names() {
        if let Some(config) = all.get(name) {
            config.entries(all)?;
        }
    }
    Ok(())
}

pub(crate) fn rule(rule: &Rule, cel: &Env) -> Result<(), Error> {
    let id = rule.id();
    let (pack, name) = id
        .split_once('/')
        .ok_or_else(|| Error::invalid(id, "an id is `<pack>/<name>`"))?;
    kebab(pack)?;
    kebab(name)?;
    if let Some(uid) = rule.uid()
        && !lighthouse_model::is_uid(uid)
    {
        return Err(Error::invalid(
            id,
            format!("uid `{uid}` is not a lowercase UUID v4"),
        ));
    }
    if rule.title.trim().is_empty() || rule.context.trim().is_empty() {
        return Err(Error::invalid(id, "title and context must not be empty"));
    }
    if !has_keyword(&rule.requirement) {
        return Err(Error::invalid(
            id,
            "the requirement needs MUST, SHOULD or MAY",
        ));
    }
    match (rule.has_check(), rule.severity) {
        (false, Some(_)) => {
            return Err(Error::invalid(
                id,
                "a rule without a `check` is documentation and has no `severity`",
            ));
        }
        (true, None) => {
            return Err(Error::invalid(
                id,
                "a rule with a `check` needs a `severity`: error, warn or info",
            ));
        }
        _ => {}
    }
    if rule.supersedes.iter().any(|r| r.trim().is_empty()) {
        return Err(Error::invalid(id, "`supersedes` entries are not empty"));
    }
    options(rule)?;
    rule.examples.iter().try_for_each(|e| example(rule, e))?;
    canonical(rule)?;
    check(rule, cel)?;
    fix(rule, cel)?;
    languages(rule, cel)
}

/// Each attribute holds to what it says of itself, and the examples of the
/// rules name attributes that exist.
fn attributes(catalog: &Catalog, cel: &Env, valid: &Catalog) -> Result<(), Error> {
    let added = catalog
        .attributes()
        .iter()
        .filter(|a| valid.attribute(a.id()).is_none());
    for attribute in added {
        attribute_alone(attribute, cel)?;
        attribute_params(attribute)?;
    }
    example_attributes(
        catalog,
        added_rules(catalog, valid).filter(|d| d.pack() != LOCAL_PACK),
    )
}

/// The rules of `catalog` that `valid` does not hold.
fn added_rules<'c>(catalog: &'c Catalog, valid: &'c Catalog) -> impl Iterator<Item = &'c Rule> {
    catalog.rules().filter(|d| valid.rule(d.id()).is_none())
}

/// The attributes the examples of `rules` set exist in `catalog`, and the
/// values are the ones their params declare.
fn example_attributes<'c>(
    catalog: &Catalog,
    rules: impl Iterator<Item = &'c Rule>,
) -> Result<(), Error> {
    for rule in rules {
        for example in &rule.examples {
            for (attribute, params) in &example.attributes {
                let Some(found) = catalog.attribute(attribute) else {
                    return Err(Error::invalid(
                        rule.id(),
                        format!("example `{}`: no attribute `{attribute}`", example.name),
                    ));
                };
                found
                    .resolve_params(params, Some(&example.language))
                    .map_err(|e| {
                        Error::invalid(rule.id(), format!("example `{}`: {e}", example.name))
                    })?;
            }
        }
    }
    Ok(())
}

/// No two rules share an id or a uid.
fn unique(catalog: &Catalog) -> Result<(), Error> {
    let mut ids = BTreeSet::new();
    let mut uids = BTreeMap::new();
    for rule in catalog.rules() {
        if !ids.insert(rule.id()) {
            return Err(Error::invalid(rule.id(), "defined twice"));
        }
        if let Some(uid) = rule.uid()
            && let Some(other) = uids.insert(uid, rule.id())
        {
            return Err(Error::invalid(
                rule.id(),
                format!(
                    "uid `{uid}` is also the uid of `{other}`; a uid is assigned once and never copied"
                ),
            ));
        }
    }
    Ok(())
}

/// A rule that supersedes another names one that exists, is not itself,
/// and has been marked superseded; no two supersede each other.
fn lifecycle<'c>(catalog: &Catalog, rules: impl Iterator<Item = &'c Rule>) -> Result<(), Error> {
    for rule in rules.filter(|d| !d.supersedes.is_empty()) {
        let id = rule.id();
        for old in &rule.supersedes {
            let fail = |reason: String| Error::invalid(id, format!("supersedes `{old}`: {reason}"));
            let Some(target) = catalog.rule(old) else {
                return Err(fail("no such rule".to_owned()));
            };
            if old == id {
                return Err(fail("a rule cannot supersede itself".to_owned()));
            }
            if target.status != RuleStatus::Superseded {
                return Err(fail(format!(
                    "it is `{}`; set its status to `superseded`",
                    target.status
                )));
            }
        }
        if let Some(cycle) = supersession_cycle(catalog, id) {
            return Err(Error::invalid(
                id,
                format!(
                    "supersession goes round in a circle: {}",
                    cycle.join(" -> ")
                ),
            ));
        }
    }
    Ok(())
}

/// The rules on a path of `supersedes` that leads from `start` back to it.
fn supersession_cycle<'c>(catalog: &'c Catalog, start: &'c str) -> Option<Vec<&'c str>> {
    let mut path = vec![start];
    let mut seen = BTreeSet::new();
    let mut stack: Vec<(&str, usize)> = vec![(start, 0)];
    while let Some((at, next)) = stack.pop() {
        let successors = catalog.rule(at).map_or(&[][..], |d| &d.supersedes[..]);
        let Some(to) = successors.get(next) else {
            path.pop();
            continue;
        };
        stack.push((at, next + 1));
        if to == start {
            path.push(start);
            return Some(path);
        }
        if seen.insert(to.as_str()) {
            path.push(to);
            stack.push((to, 0));
        }
    }
    None
}

fn fix(rule: &Rule, cel: &Env) -> Result<(), Error> {
    let id = rule.id();
    let given = rule
        .languages
        .iter()
        .filter_map(|(language, l)| Some((format!("languages.{language}.fix"), l.fix.as_ref()?)));
    let blocks = rule
        .fix
        .iter()
        .map(|fix| ("fix".to_owned(), fix))
        .chain(given);
    for (place, fix) in blocks {
        if let Some(reason) = fix.problem(cel, rule) {
            return Err(Error::invalid(id, format!("{place}: {reason}")));
        }
    }
    let fixed = rule.examples.iter().any(|e| {
        e.kind == ExampleKind::Invalid
            && !e.fixed.is_empty()
            && rule.fix_in(&e.language).is_some_and(Fix::deterministic)
    });
    if rule.fixes().any(Fix::deterministic) && !fixed {
        return Err(Error::invalid(
            id,
            "a fixable rule needs an invalid example with `fixed`",
        ));
    }
    for example in rule.examples.iter().filter(|e| !e.fixed.is_empty()) {
        let fail =
            |reason: &str| Error::invalid(id, format!("example `{}`: {reason}", example.name));
        if rule.fixes().next().is_none() {
            return Err(fail("`fixed` needs a `fix` on the rule"));
        }
        if example.kind != ExampleKind::Invalid {
            return Err(fail("only an invalid example has `fixed`"));
        }
        if rule.fix_in(&example.language).is_none() {
            return Err(fail(&format!(
                "`fixed` needs a fix for language `{}`",
                example.language
            )));
        }
        let mut seen = BTreeSet::new();
        for file in &example.fixed {
            if !example.files.iter().any(|f| f.path == file.path) || !seen.insert(&file.path) {
                return Err(fail(&format!(
                    "`fixed` file `{}` is not a file of the example, or is repeated",
                    file.path
                )));
            }
        }
    }
    Ok(())
}

fn options(rule: &Rule) -> Result<(), Error> {
    let empty = crate::OptionsSchema::default();
    let schema = rule.params.as_ref().unwrap_or(&empty);
    let languages = rule.languages.iter().map(|(l, s)| (l.as_str(), &s.params));
    option_schema(rule.id(), schema, languages)
}

/// What an attribute holds to on its own: its id, subject, field,
/// description and blocks.
fn attribute_alone(attribute: &crate::Attribute, cel: &Env) -> Result<(), Error> {
    let id = attribute.id();
    let invalid = |reason: String| Error::invalid(id, reason);
    let (pack, name) = id
        .split_once('/')
        .ok_or_else(|| invalid("an id is `<pack>/<name>`".to_owned()))?;
    kebab(pack)?;
    kebab(name)?;
    if !attribute.subject.supported() {
        return Err(invalid(format!(
            "subject `{}` is not supported yet",
            attribute.subject.name()
        )));
    }
    if let Some(problem) = crate::name::problem(&attribute.field) {
        return Err(invalid(format!("field {problem}")));
    }
    if crate::RESERVED_FIELDS.contains(&attribute.field.as_str()) {
        return Err(invalid(format!("field `{}` is reserved", attribute.field)));
    }
    if attribute.description.trim().is_empty() {
        return Err(invalid("a description is required".to_owned()));
    }
    for (language, block) in attribute.values() {
        let what = language.map_or("value".to_owned(), |l| format!("languages.{l}.value"));
        let block = block.cel();
        if let Some(problem) = crate::check::variables_problem(cel, &block.variables) {
            return Err(invalid(format!("{what}: {problem}")));
        }
        if let Some(problem) = crate::expression::compile_problem(
            cel,
            &format!("{what} expression"),
            &block.expression,
        ) {
            return Err(invalid(problem));
        }
    }
    Ok(())
}

/// The params an attribute declares: the same rules as a rule's options.
fn attribute_params(attribute: &crate::Attribute) -> Result<(), Error> {
    let empty = crate::OptionsSchema::default();
    let schema = attribute.params.as_ref().unwrap_or(&empty);
    let languages = attribute
        .languages
        .iter()
        .map(|(l, s)| (l.as_str(), &s.params));
    option_schema(attribute.id(), schema, languages)
}

fn option_schema<'a>(
    id: &str,
    schema: &crate::OptionsSchema,
    languages: impl Iterator<Item = (&'a str, &'a serde_json::Map<String, serde_json::Value>)>,
) -> Result<(), Error> {
    if schema.additional_properties {
        return Err(Error::invalid(
            id,
            "`options.additionalProperties` must be false: undeclared options are refused",
        ));
    }
    for (key, property) in &schema.properties {
        if let Some(problem) = crate::name::problem(key) {
            return Err(Error::invalid(id, format!("params key {problem}")));
        }
        if property.reference.is_some() && property.target().is_none() {
            return Err(Error::invalid(
                id,
                format!("option `{key}` refers to a shape the spec does not define"),
            ));
        }
        if property.check(&property.default, "default").is_err() {
            return Err(Error::invalid(
                id,
                format!(
                    "option `{key}` has a default that is not {}",
                    property.describe()
                ),
            ));
        }
        if property.description.trim().is_empty() {
            return Err(Error::invalid(
                id,
                format!("option `{key}` needs a description"),
            ));
        }
        if property.strict_default
            && !matches!(
                property.kind,
                Some(crate::OptionType::Boolean | crate::OptionType::Array)
            )
        {
            return Err(Error::invalid(
                id,
                format!("option `{key}` uses `strictDefault` but is neither a boolean nor a list"),
            ));
        }
        if property.strict_default
            && property.kind == Some(crate::OptionType::Array)
            && property
                .items
                .as_ref()
                .is_none_or(|items| items.values.is_empty())
        {
            return Err(Error::invalid(
                id,
                format!("option `{key}` uses `strictDefault` but has no enumerated items"),
            ));
        }
    }
    if let Some(kinds) = schema.properties.get(KINDS) {
        kinds_shape(id, kinds)?;
    }
    for (language, params) in languages {
        for (key, value) in params {
            let property = schema.properties.get(key).ok_or_else(|| {
                Error::invalid(
                    id,
                    format!("`languages.{language}` sets unknown option `{key}`"),
                )
            })?;
            if let Err(problem) = property.check(value, &format!("option `{key}`")) {
                return Err(Error::invalid(
                    id,
                    format!(
                        "`languages.{language}` sets option `{key}` to a value that is not {} ({problem})",
                        property.describe()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The `kinds` option lists kinds: `items.enum` names each one once, and the
/// default (checked against the items with the other defaults) is some of them.
fn kinds_shape(id: &str, kinds: &crate::OptionSchema) -> Result<(), Error> {
    let fail = |reason: &str| Error::invalid(id, format!("option `{KINDS}` {reason}"));
    let Some(items) = kinds
        .items
        .as_deref()
        .filter(|_| kinds.kind == Some(OptionType::Array))
    else {
        return Err(fail("must be a list with `items`"));
    };
    let declared: BTreeSet<&str> = items
        .values
        .iter()
        .filter_map(serde_json::Value::as_str)
        .filter(|kind| !kind.is_empty())
        .collect();
    if declared.is_empty() || declared.len() != items.values.len() {
        return Err(fail("needs `items.enum`: unique, non-empty strings"));
    }
    Ok(())
}

fn example(rule: &Rule, example: &Example) -> Result<(), Error> {
    let id = rule.id();
    let fail = |reason: String| Error::invalid(id, format!("example `{}`: {reason}", example.name));
    if example.name.trim().is_empty() || example.language.is_empty() {
        return Err(Error::invalid(id, "an example needs a name and a language"));
    }
    if example.files.is_empty() {
        return Err(fail("has no files".to_owned()));
    }
    let mut paths = BTreeSet::new();
    for file in &example.files {
        if !is_relative(&file.path) || !paths.insert(&file.path) {
            return Err(fail(format!(
                "file path `{}` is not a plain relative path, or is repeated",
                file.path
            )));
        }
    }
    if example.kind == ExampleKind::Valid && !example.expect.is_empty() {
        return Err(fail("a valid example expects no diagnostics".to_owned()));
    }
    if example.kind == ExampleKind::Invalid && example.expect.is_empty() {
        return Err(fail(
            "an invalid example expects at least one diagnostic".to_owned(),
        ));
    }
    if example.files.len() > 1 && example.expect.iter().any(|expect| expect.path.is_none()) {
        return Err(fail(
            "an example of several files names the file of each expected line (`path`)".to_owned(),
        ));
    }
    for path in example
        .expect
        .iter()
        .filter_map(|expect| expect.path.as_ref())
    {
        if !paths.contains(path) {
            return Err(fail(format!(
                "expects a diagnostic in `{path}`, which is not a file of the example"
            )));
        }
    }
    let mut conflicts = BTreeSet::new();
    for other in &example.conflicts {
        if other == id
            || !other
                .split_once('/')
                .is_some_and(|(p, n)| kebab(p).is_ok() && kebab(n).is_ok())
            || !conflicts.insert(other)
        {
            return Err(fail(format!(
                "conflict `{other}` is not the id of another rule, or is repeated"
            )));
        }
    }
    rule.resolve_options(&example.params, Some(&example.language))
        .map(drop)
}

/// A language has at most one canonical example per kind.
fn canonical(rule: &Rule) -> Result<(), Error> {
    let mut seen = BTreeSet::new();
    for example in rule.examples.iter().filter(|e| e.canonical) {
        if !seen.insert((example.language.as_str(), example.kind.to_string())) {
            return Err(Error::invalid(
                rule.id(),
                format!(
                    "more than one canonical {} example for language `{}`",
                    example.kind, example.language
                ),
            ));
        }
    }
    Ok(())
}

fn check(rule: &Rule, cel: &Env) -> Result<(), Error> {
    let id = rule.id();
    if let Some(check) = &rule.check
        && let Some(reason) = check.kind.block().problem(cel, rule.scope.subject)
    {
        return Err(Error::invalid(id, reason));
    }
    let has = |kind| rule.examples.iter().any(|e| e.kind == kind);
    if rule.automated() && !(has(ExampleKind::Valid) && has(ExampleKind::Invalid)) {
        return Err(Error::invalid(
            id,
            "a checked rule needs a valid and an invalid example",
        ));
    }
    Ok(())
}

/// What a language gives holds to what a block of its type holds to at the
/// rule, and to what the rule says: the same `scope.subject`, so the same
/// meaning; a program that matches the options the rule has; and a check in
/// every language the rule applies to when the rule has none of its own.
fn languages(rule: &Rule, cel: &Env) -> Result<(), Error> {
    let id = rule.id();
    let empty = crate::OptionsSchema::default();
    let options = rule.params.as_ref().unwrap_or(&empty);
    let matrix = |place: String, program: Option<&Program>| match program
        .and_then(|p| p.matrix_option_problem(options))
    {
        Some(why) => Err(Error::invalid(id, format!("{place}: {why}"))),
        None => Ok(()),
    };
    matrix(
        "check".to_owned(),
        rule.check.as_ref().and_then(|c| c.kind.program()),
    )?;
    matrix(
        "fix".to_owned(),
        rule.fix.as_ref().and_then(|f| f.kind.program()),
    )?;
    for (language, spec) in &rule.languages {
        let fail = |what: &str, why: &str| {
            Error::invalid(id, format!("`languages.{language}.{what}`: {why}"))
        };
        match &spec.check {
            Some(check) => {
                language_check(rule, cel, check).map_err(|why| fail("check", &why))?;
                matrix(
                    format!("`languages.{language}.check`"),
                    check.kind.program(),
                )?;
            }
            None if rule.check.is_none() && rule.checks().next().is_some() => {
                return Err(Error::invalid(
                    id,
                    format!(
                        "`languages.{language}` has no `check`, and the rule has none of its own"
                    ),
                ));
            }
            None => {}
        }
        if let Some(fix) = &spec.fix {
            language_fix(rule, fix).map_err(|why| fail("fix", why))?;
            matrix(format!("`languages.{language}.fix`"), fix.kind.program())?;
        }
    }
    Ok(())
}

/// What is wrong with the `check` block a language gives for `rule`.
fn language_check(rule: &Rule, cel: &Env, check: &Check) -> Result<(), String> {
    let subject = rule.scope.subject;
    if let Some(why) = check.kind.block().problem(cel, subject) {
        return Err(why.strip_prefix("check: ").unwrap_or(&why).to_owned());
    }
    let selects = check.kind.block().select(subject);
    if selects.is_some_and(|select| Some(select) != Select::of(subject)) {
        return Err(format!(
            "`select` is the rule's `scope.subject` (`{subject}`) or absent"
        ));
    }
    let own_command = rule
        .check
        .as_ref()
        .is_none_or(|c| c.kind.block().judges_project());
    let command = check.kind.block().judges_project();
    if subject.run_scope() == RunScope::Project && !(command && own_command) {
        return Err(
            "a rule judged over the project gives only `command` blocks, \
                    and only when its own check is a command"
                .to_owned(),
        );
    }
    Ok(())
}

/// What is wrong with the `fix` block a language gives for `rule`.
fn language_fix(rule: &Rule, fix: &Fix) -> Result<(), &'static str> {
    let kinds: BTreeSet<&str> = rule.fixes().map(|f| f.kind.name()).collect();
    if kinds.len() > 1 || !fix.kind.block().per_language() {
        return Err(
            "the fixes of a rule are all `cel` or all `command`; a fix by a model \
                    is the rule's own",
        );
    }
    // The fix plan holds these once for the rule, and the blocks write them
    // all the same.
    let settings = |f: &Fix| (f.safety, f.priority, f.scope(FixScope::Files));
    if rule.fixes().any(|other| settings(other) != settings(fix)) {
        return Err("the fixes of a rule agree on `safety`, `priority` and `scope`");
    }
    Ok(())
}

fn kebab(name: &str) -> Result<(), Error> {
    let ok = !name.is_empty()
        && name.split('-').all(|part| {
            !part.is_empty()
                && part
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        });
    if ok {
        Ok(())
    } else {
        Err(Error::invalid(name, "not a kebab-case name"))
    }
}

fn sources(catalog: &Catalog) -> Result<(), Error> {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for source in &catalog.sources {
        let fail = |reason: &str| Error::invalid(&source.reference, reason);
        if !seen.insert((&source.reference, &source.text)) {
            return Err(fail("listed twice"));
        }
        match (source.rules.is_empty(), &source.omitted) {
            (true, None) => return Err(fail("maps to no rule and has no `omitted` reason")),
            (false, Some(_)) => return Err(fail("has rules and an `omitted` reason")),
            (true, Some(reason)) if reason.trim().is_empty() => {
                return Err(fail("`omitted` reason is empty"));
            }
            _ => {}
        }
        if let Some(id) = source.rules.iter().find(|id| catalog.rule(id).is_none()) {
            return Err(Error::invalid(
                &source.reference,
                format!("maps to unknown rule `{id}`"),
            ));
        }
    }
    Ok(())
}
