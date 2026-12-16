//! Reads one fact the way a check's expression would, for the tests that hold
//! what the facts depend on. Not part of the API.

use lighthouse_model::ucm::{File, Model, Symbol};
use lighthouse_plugin::{Context, Error, Queries, Text, Workspace};
use serde_json::Value;

use lighthouse_spec::Env;

use crate::{Composition, builder::Builder, facts, indexes::Computed, library::Needs};

/// The value of `fact` of `symbol`, as an expression that mentions it sees it.
pub fn symbol_fact(
    cel: &Env,
    (ctx, model): (&Context, &(dyn Model + Sync)),
    symbol: &Symbol,
    fact: &'static str,
) -> Result<Value, Error> {
    let needs = Needs::of(cel, [format!("x.{fact}").as_str()], []);
    let indexes = Computed::new(model, ctx.workspace);
    let builder = Builder::new(ctx, &indexes, &needs)?;
    Ok(builder.symbol(symbol)[fact].clone())
}

/// The value of `fact` of `file`, whose text is `text`.
pub fn file_fact(
    cel: &Env,
    (ctx, model): (&Context, &(dyn Model + Sync)),
    file: &File,
    text: &str,
    fact: &'static str,
) -> Result<Value, Error> {
    let needs = Needs::of(cel, [format!("x.{fact}").as_str()], []);
    let indexes = Computed::new(model, ctx.workspace);
    let builder = Builder::new(ctx, &indexes, &needs)?;
    Ok(builder.file(file, &Text::given(text))[fact].clone())
}

/// The indexes of `model` as a fixer pulls them, made from the model alone.
pub fn queries<'a>(model: &'a (dyn Model + Sync), ws: &'a Workspace) -> impl Queries + 'a {
    Computed::new(model, ws)
}

/// The fields every node of a list carries about a symbol.
pub fn node_fields(project: &dyn Model, symbol: &Symbol) -> Vec<String> {
    facts::node(project, symbol)
        .as_object()
        .map(|fields| fields.keys().cloned().collect())
        .unwrap_or_default()
}

/// The libraries (id and version) a rule's expressions call, and its
/// check revision with `versions` standing in for the versions of those
/// libraries: what the stored findings of the rule depend on.
pub fn revision(
    comp: &Composition,
    rule: &lighthouse_spec::Rule,
    versions: impl Fn(&str) -> Option<String>,
) -> Result<(std::collections::BTreeMap<String, String>, String), String> {
    let check = crate::check::Check::new(comp, rule)
        .map_err(|e| e.to_string())?
        .ok_or("the rule has no program check")?;
    let used = check.libraries();
    let shown: std::collections::BTreeMap<String, String> = used
        .iter()
        .map(|(id, version)| (id.clone(), versions(id).unwrap_or_else(|| version.clone())))
        .collect();
    let revision = crate::check::revision(rule, &shown).map_err(|e| e.to_string())?;
    Ok((used, revision))
}

/// What the expressions of the rule or attribute `id` of `catalog` read, as a
/// structured value, for the tests that hold the reads across a rewrite: for a
/// rule, `check` and, when its fix is CEL, `fix` (each builds its own facts);
/// for an attribute, one entry per block, by language. Each entry is the
/// `Reads` and the class they make.
pub fn needs(
    comp: &Composition,
    catalog: &lighthouse_spec::Catalog,
    id: &str,
) -> Result<Value, String> {
    use lighthouse_plugin::{Reads, Rule};
    let entry = |reads: &Reads| {
        serde_json::json!({
            "class": crate::fact::class_of(reads),
            "reads": reads,
        })
    };
    if let Some(rule) = catalog.rules().find(|rule| rule.id() == id) {
        let check = crate::check::Check::new(comp, rule)
            .map_err(|e| e.to_string())?
            .ok_or("the rule has no program check")?;
        let mut found = serde_json::Map::new();
        found.insert(
            "check".to_owned(),
            check.reads().map_or(
                Value::Null,
                |(sort, reads)| serde_json::json!({ "sort": sort, "read": entry(&reads) }),
            ),
        );
        let own = rule.fix.as_ref().map(|fix| (None, fix));
        let given = rule
            .languages
            .iter()
            .filter_map(|(id, spec)| Some((Some(id.as_str()), spec.fix.as_ref()?)));
        for (language, fix) in own.into_iter().chain(given) {
            if let lighthouse_spec::FixKind::Cel(lighthouse_spec::CelFix { edits, .. }) = &fix.kind
            {
                let reads = crate::fix::cel::EditsFixer::new(comp, rule, edits, language)
                    .map_err(|e| e.to_string())?
                    .reads();
                let key = language.map_or("fix".to_owned(), |id| format!("fix.{id}"));
                found.insert(key, entry(&reads));
            }
        }
        return Ok(Value::Object(found));
    }
    let attribute = catalog
        .attributes()
        .iter()
        .find(|attribute| attribute.id() == id)
        .ok_or(format!("no rule or attribute {id}"))?;
    let compiled = crate::attribute::Compiled::new(comp, attribute).map_err(|e| e.to_string())?;
    Ok(Value::Object(
        compiled
            .reads()
            .iter()
            .map(|(language, reads)| (language.clone(), entry(reads)))
            .collect(),
    ))
}
