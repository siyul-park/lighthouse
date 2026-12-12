//! A `cel` fix: one expression that returns the edits, evaluated for the
//! subject of a finding with the variables of its check.

use std::sync::Arc;

use cel::{Context, ExecutionError, Program, common::value::Val};
use lighthouse_plugin::{Error as PluginError, FixRequest, Text, ValuesRequest};
use lighthouse_spec::{
    AttributeRef, CelCheck, Decision, OBJECT, PARAMS, REQUEST, Select, VARIABLES,
};
use serde_json::{Map, Value, json};

use super::{
    edits::{self, Lowered, Place},
    object::{Lookup, Object},
};
use crate::{
    Composition, Error, attribute,
    builder::{Builder, Over, span},
    eval::{Var, cel_fact, compile, compile_shared, to_json},
    glob::slashed,
    indexes::Queried,
    library::{self, Needs},
    manifest::rule_options,
    views::{Fields, Request, View},
};

/// The edits and the variables of a check, compiled.
pub(crate) struct CelFix {
    edits: Program,
    variables: Vec<(String, Arc<Program>)>,
    /// The node the edits or a variable read as `object`, when they do.
    object: Option<Object>,
    needs: Needs,
    decision: Decision,
    /// The attributes the expressions read.
    attributes: Vec<AttributeRef>,
    library: Context<'static, 'static>,
    /// Per variable, whether it reads nothing of the finding: its value is the
    /// same for every finding of one file.
    shared: Vec<bool>,
    /// Per variable, whether the edits read it, directly or through another:
    /// the others are not evaluated.
    used: Vec<bool>,
}

/// The file as a value and the variables that read nothing of the finding.
struct FileValues {
    file: Option<Var>,
    variables: Vec<(String, Var)>,
}

/// `variables` of a fix: the ones that read nothing of the finding, which the
/// file holds, and the ones found for this finding. The values are read in
/// place by every evaluation, never copied.
#[derive(Clone, Copy)]
struct FixVariables<'a> {
    shared: &'a [(String, Var)],
    own: &'a [(String, Var)],
}

impl Fields for FixVariables<'_> {
    fn field(&self, name: &str) -> Result<&(dyn Val + 'static), ExecutionError> {
        self.own
            .iter()
            .chain(self.shared)
            .find(|(variable, _)| variable == name)
            .map(|(_, value)| value.as_ref())
            .ok_or_else(|| ExecutionError::no_such_key(name))
    }
}

impl CelFix {
    pub(crate) fn new(comp: &Composition, decision: &Decision, edits: &str) -> Result<Self, Error> {
        let cel = comp.cel();
        let id = decision.id();
        let check = decision.check.as_ref().and_then(|check| match &check.kind {
            lighthouse_spec::CheckKind::Cel(cel) => Some(cel.clone()),
            lighthouse_spec::CheckKind::Model(model) => model.as_cel(decision.scope.subject),
            _ => None,
        });
        let (variables, select) = check.as_ref().map_or((Vec::new(), None), |cel: &CelCheck| {
            (cel.variables.clone(), cel.selects(decision.scope.subject))
        });
        let mut library = cel.context();
        let declared = library::declare_variables(cel, id, &mut library, &variables)?;
        let (values, bodies) = (declared.values, declared.bodies);
        let edits = compile(cel, id, "fix edits", edits)?;
        let variables: Vec<(String, Arc<Program>)> = values
            .into_iter()
            .map(|v| {
                Ok((
                    v.name.clone(),
                    compile_shared(cel, id, &format!("variable `{}`", v.name), &v.expression)?,
                ))
            })
            .collect::<Result<_, Error>>()?;
        let level = crate::cel_rule::file_level(&variables);
        let shared = |name: &str| {
            variables
                .iter()
                .zip(&level)
                .any(|((variable, _), file_level)| *file_level && variable == name)
        };
        library::check_scope(cel, id, &declared.functions, &bodies, &shared)?;
        let mut per_finding: Vec<&str> = Vec::new();
        let shared_by_finding: Vec<bool> = variables
            .iter()
            .zip(&level)
            .map(|((name, program), file_level)| {
                let reads = lighthouse_spec::root_reads(program, REQUEST);
                let same = *file_level
                    && !reads.fields.contains("finding")
                    && !lighthouse_spec::variable_reads(program)
                        .iter()
                        .any(|n| per_finding.contains(&n.as_str()));
                if !same {
                    per_finding.push(name);
                }
                same
            })
            .collect();
        let read = [&edits]
            .into_iter()
            .chain(variables.iter().map(|(_, program)| program.as_ref()))
            .chain(bodies.iter().map(Arc::as_ref))
            .collect::<Vec<&Program>>();
        library::check_calls(
            comp,
            id,
            &library,
            &declared.functions,
            read.iter().copied(),
        )?;
        let names: Vec<&str> = variables.iter().map(|(name, _)| name.as_str()).collect();
        library::check_roots(id, &names, read.iter().copied(), true)?;
        let (used, called) = library::reached(&variables, &declared.functions, &bodies, &[&edits]);
        let reached = library::read_by(&[&edits], &variables, &used, &bodies, &called);
        let object = reached
            .iter()
            .any(|program| lighthouse_spec::program_identifiers(program).contains(OBJECT))
            .then(|| {
                let identity = check.as_ref().is_some_and(|check| check.identity.is_some());
                Object::of(
                    select.or_else(|| Select::of(decision.scope.subject)),
                    identity,
                )
                .map_err(|why| Error::invalid(id, format!("fix: {why}")))
            })
            .transpose()?;
        let needs = Needs::reading_attributed(reached, decision.attribute_use().fields().clone());
        Ok(Self {
            needs,
            used,
            edits,
            variables,
            object,
            decision: decision.clone(),
            attributes: decision.attribute_use().refs().to_vec(),
            library,
            shared: shared_by_finding,
        })
    }

    /// The edits for the finding of `request`; why there are none when the
    /// expression returns an empty list.
    pub(crate) fn lower(&self, id: &str, request: &FixRequest) -> Result<Lowered, PluginError> {
        let fail = |message: String| PluginError::Failed(format!("{id}: fix: {message}"));
        let finding = request.finding;
        let project = request.project;
        let file = project.file(&finding.file);
        let language = file.map(|f| f.lang.as_str());
        let options = rule_options(&self.decision, request.options, language)?;
        let indexes = Queried::new(request.queries);
        let over = Over {
            model: project,
            indexes: &indexes,
            ws: request.workspace,
        };
        let builder = Builder::over(over, &self.needs, language.unwrap_or_default());
        let FileValues {
            file: file_value,
            variables: shared,
        } = file_values(request.values);
        let mut own: Vec<(String, Var)> = Vec::new();
        let mut scope = self.library.new_inner_scope();
        let finding_value = cel_fact(&json!({
            "message": finding.message,
            "file": slashed(&finding.file),
            "span": span(&finding.file, finding.span),
            "symbol": finding.symbol.clone().unwrap_or_default(),
            "evidence": if finding.evidence.is_null() { json!({}) } else { finding.evidence.clone() },
            "fingerprint": finding.fingerprint.as_str(),
        }));
        // An attribute with no value for the language leaves the fix nothing
        // to read: it proposes no edits.
        let Some(read) = attribute::read(
            request.queries,
            &self.attributes,
            &slashed(&finding.file),
            id,
        )?
        else {
            return Ok(Ok(Vec::new()));
        };
        if let Some(object) = self.object {
            let lookup = Lookup {
                object,
                finding,
                project,
                builder: &builder,
                text: request.text,
                file: file_value.as_ref(),
                attributes: &read,
            };
            let object = lookup
                .object()
                .map_err(|why| fail(format!("`object` of the finding: {why}")))?;
            scope.add_variable_as_val(OBJECT, object);
        }
        scope.add_variable_as_val(PARAMS, cel_fact(&Value::Object(options.clone())));
        let asked = Request::new(
            self.decision.id(),
            self.decision.severity.map_or("", |s| s.as_str()),
            language.unwrap_or_default(),
        )
        .about(finding_value);
        if let Some(file_value) = file_value {
            asked.set_file(file_value);
        }
        scope.add_variable_as_val(REQUEST, Box::new(asked));
        for (((name, program), shared_one), used) in
            self.variables.iter().zip(&self.shared).zip(&self.used)
        {
            if *shared_one || !*used {
                continue;
            }
            let bound = {
                let mut inner = scope.new_inner_scope();
                inner.add_variable_as_val(
                    VARIABLES,
                    Box::new(View(FixVariables {
                        shared: &shared,
                        own: &own,
                    })),
                );
                program
                    .execute(&inner)
                    .map_err(|e| fail(format!("variable `{name}`: {e}")))?
            };
            let held = Var::try_from(bound)
                .map_err(|_| fail(format!("variable `{name}`: the value cannot be held")))?;
            own.push((name.clone(), held));
        }
        scope.add_variable_as_val(
            VARIABLES,
            Box::new(View(FixVariables {
                shared: &shared,
                own: &own,
            })),
        );
        let returned = self
            .edits
            .execute(&scope)
            .map_err(|e| fail(e.to_string()))?;
        let Value::Array(list) = to_json(&returned) else {
            return Err(fail("`edits` is not a list".to_owned()));
        };
        if let Some(error) = builder.failure() {
            return Err(error);
        }
        let place = Place {
            project,
            file: &finding.file,
            text: request.text,
        };
        Ok(edits::lower(&list, &place))
    }

    /// The file and the variables that read nothing of the finding, as JSON:
    /// `{"file": ..., "variables": {name: value}}`.
    pub(crate) fn values(&self, id: &str, request: &ValuesRequest) -> Result<Value, PluginError> {
        let language = request
            .project
            .file(request.file)
            .map(|f| f.lang.as_str())
            .unwrap_or_default();
        let options = rule_options(&self.decision, request.options, Some(language))?;
        let indexes = Queried::new(request.queries);
        let over = Over {
            model: request.project,
            indexes: &indexes,
            ws: request.workspace,
        };
        let builder = Builder::over(over, &self.needs, language);
        let needs_file = self.needs.request_file() || self.object == Some(Object::File);
        let file = request
            .project
            .file(request.file)
            .filter(|_| needs_file)
            .map(|f| builder.file(f, &Text::given(request.text)));
        let file = match file {
            Some(mut file) => {
                let Some(read) = attribute::read(
                    request.queries,
                    &self.attributes,
                    &request.file.to_string_lossy(),
                    id,
                )?
                else {
                    return Ok(json!({ "file": null, "variables": {} }));
                };
                attribute::inject_file(&mut file, &read);
                Some(file)
            }
            None => None,
        };
        let mut scope = self.library.new_inner_scope();
        scope.add_variable_as_val(PARAMS, cel_fact(&Value::Object(options)));
        let held = Request::new(
            self.decision.id(),
            self.decision.severity.map_or("", |s| s.as_str()),
            language,
        );
        if let Some(file) = &file {
            held.set_file(cel_fact(file));
        }
        scope.add_variable_as_val(REQUEST, Box::new(held));
        let mut variables = Map::new();
        let mut own: Vec<(String, Var)> = Vec::new();
        for (((name, program), shared), used) in
            self.variables.iter().zip(&self.shared).zip(&self.used)
        {
            if !*shared || !*used {
                continue;
            }
            let fail =
                |e: String| PluginError::Failed(format!("{id}: fix: variable `{name}`: {e}"));
            let bound = {
                let mut inner = scope.new_inner_scope();
                inner.add_variable_as_val(
                    VARIABLES,
                    Box::new(View(FixVariables {
                        shared: &[],
                        own: &own,
                    })),
                );
                program.execute(&inner).map_err(|e| fail(e.to_string()))?
            };
            variables.insert(name.clone(), to_json(&bound));
            let held =
                Var::try_from(bound).map_err(|_| fail("the value cannot be held".to_owned()))?;
            own.push((name.clone(), held));
        }
        if let Some(error) = builder.failure() {
            return Err(error);
        }
        Ok(json!({ "file": file, "variables": variables }))
    }
}

/// The values of [`CelFix::values`] as the CEL runtime reads them.
fn file_values(values: &Value) -> FileValues {
    let file = values.get("file").filter(|f| !f.is_null()).map(cel_fact);
    let variables = values
        .get("variables")
        .and_then(Value::as_object)
        .map(|vars| {
            vars.iter()
                .map(|(name, value)| (name.clone(), cel_fact(value)))
                .collect()
        })
        .unwrap_or_default();
    FileValues { file, variables }
}
