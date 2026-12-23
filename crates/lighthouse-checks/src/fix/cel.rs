//! A `cel` fix: one expression that returns the edits, evaluated for the
//! subject of a finding with the variables of its check.

use std::sync::Arc;

use lighthouse_model::ucm::SymbolId;
use lighthouse_plugin::{Error as PluginError, FixRequest, Text, ValuesRequest};
use lighthouse_spec::{AttributeRef, Rule, Select, SharedProgram};
use serde_json::{Value, json};

use super::{
    edits::{self, Lowered, Place},
    object::{Lookup, Object},
};
use crate::{
    Composition, Error, attribute,
    builder::{Builder, Over, span},
    eval::{Var, cel_var, compile, to_json},
    indexes::Queried,
    library::{self, FileScope, NodeScope, Role, Variables},
    manifest::rule_options,
    views::Request,
};

/// The edits and the variables of a check, compiled.
pub(crate) struct EditsFixer {
    edits: Arc<SharedProgram>,
    variables: Variables,
    /// The node the edits or a variable read as `object`, when they do.
    object: Option<Object>,
    rule: Rule,
    /// The attributes the expressions read.
    attributes: Vec<AttributeRef>,
}

/// The file as a value and the variables that read nothing of the finding.
struct FileValues {
    file: Option<Var>,
    variables: Vec<(String, Var)>,
}

impl EditsFixer {
    /// The fix by `edits` for the files of `language`, which reads the
    /// variables of the check that judges them (the rule's own when `None`).
    pub(crate) fn new(
        comp: &Composition,
        rule: &Rule,
        edits: &str,
        language: Option<&str>,
    ) -> Result<Self, Error> {
        let cel = comp.cel();
        let id = rule.id();
        let check = match language {
            Some(language) => rule.cel_check_in(language),
            None => rule.own_cel_check(),
        };
        let (variables, select) = check.as_ref().map_or((Vec::new(), None), |check| {
            (check.variables.clone(), check.selects(rule.scope.subject))
        });
        let edits = compile(cel, id, "fix edits", edits)?;
        let variables = library::variables(
            comp,
            id,
            &variables,
            &[&edits],
            Role::Fix,
            rule.attribute_use()
                .in_block(language.unwrap_or_default())
                .fields(),
        )?;
        let object = variables
            .reads_object
            .then(|| {
                let identity = check.as_ref().is_some_and(|check| check.identity.is_some());
                Object::of(select.or_else(|| Select::of(rule.scope.subject)), identity)
                    .map_err(|why| Error::invalid(id, format!("fix: {why}")))
            })
            .transpose()?;
        Ok(Self {
            edits,
            variables,
            object,
            rule: rule.clone(),
            attributes: rule
                .attribute_use()
                .in_block(language.unwrap_or_default())
                .refs()
                .to_vec(),
        })
    }

    /// What the edits and the variables they reach read of the code model.
    pub(crate) fn reads(&self) -> lighthouse_plugin::Reads {
        self.variables.needs.reads()
    }

    /// The edits for the finding of `request`; why there are none when the
    /// expression returns an empty list.
    pub(crate) fn lower(&self, id: &str, request: &FixRequest) -> Result<Lowered, PluginError> {
        let fail = |message: String| PluginError::Failed(format!("{id}: fix: {message}"));
        let finding = request.finding;
        let project = request.project;
        let language = project.file(&finding.file).map(|f| f.analysis_language());
        let options = rule_options(&self.rule, request.options, language)?;
        let indexes = Queried::new(request.queries);
        let over = Over {
            model: project,
            indexes: &indexes,
            ws: request.workspace,
        };
        let builder = Builder::over(over, &self.variables.needs, language.unwrap_or_default())
            .with_attributes(&self.attributes, request.queries);
        let FileValues {
            file: file_value,
            variables: found,
        } = file_values(request.values);
        let read = attribute::read(request.queries, &self.attributes, &finding.file)?;
        let object = self
            .object
            .map(|object| {
                Lookup {
                    object,
                    finding,
                    project,
                    builder: &builder,
                    text: request.text,
                    file: file_value.as_ref(),
                    attributes: &read,
                }
                .object()
                .map_err(|why| fail(format!("`object` of the finding: {why}")))
            })
            .transpose()?;
        let asked = Request::new(
            self.rule.id(),
            self.rule.severity.map_or("", |s| s.as_str()),
            language.unwrap_or_default(),
        )
        .about(cel_var(&json!({
            "message": finding.message,
            "span": span(&finding.file, finding.span),
            "symbol": finding.symbol.clone().unwrap_or_default(),
            "evidence": if finding.evidence.is_null() { json!({}) } else { finding.evidence.clone() },
            "fingerprint": finding.fingerprint.as_str(),
        })));
        if let Some(file_value) = file_value {
            asked.set_file(file_value);
        }
        let file = FileScope::found(
            &self.variables,
            cel_var(&Value::Object(options)),
            asked,
            found,
        )
        .map_err(fail)?;
        let of = finding
            .symbol
            .as_deref()
            .and_then(SymbolId::parse)
            .map(|id| id.module().to_owned())
            .or_else(|| crate::base::file_module(project, project.file(&finding.file)?));
        let node = NodeScope::new(&file, object.as_deref())
            .in_module(builder.request_module(&file, of.as_deref()));
        let mut scope = self.variables.library.new_inner_scope();
        scope.set_variable_resolver(&node);
        let returned = match self.edits.execute(&scope) {
            Ok(returned) => returned,
            // What the fix reads is not available for the language of the
            // file: it proposes no edits there.
            Err(e)
                if self
                    .variables
                    .absent
                    .field(&e, language.unwrap_or_default(), &self.edits)
                    .is_some() =>
            {
                return Ok(Ok(Vec::new()));
            }
            Err(e) => {
                return Err(fail(
                    node.failure().map_or_else(|| e.to_string(), str::to_owned),
                ));
            }
        };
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
            .map(|f| f.analysis_language())
            .unwrap_or_default();
        let options = rule_options(&self.rule, request.options, Some(language))?;
        let indexes = Queried::new(request.queries);
        let over = Over {
            model: request.project,
            indexes: &indexes,
            ws: request.workspace,
        };
        let builder = Builder::over(over, &self.variables.needs, language)
            .with_attributes(&self.attributes, request.queries);
        let needs_file = self.variables.needs.request_file() || self.object == Some(Object::File);
        let file = request
            .project
            .file(request.file)
            .filter(|_| needs_file)
            .map(|f| builder.file(f, &Text::given(request.text)));
        let file = match file {
            Some(mut file) => {
                let read = attribute::read(request.queries, &self.attributes, request.file)?;
                attribute::inject_file(&mut file, &read);
                Some(file)
            }
            None => None,
        };
        let held = Request::new(
            self.rule.id(),
            self.rule.severity.map_or("", |s| s.as_str()),
            language,
        );
        if let Some(file) = &file {
            held.set_file(cel_var(file));
        }
        let scope = FileScope::new(
            &self.variables,
            cel_var(&Value::Object(options)),
            held,
            self.variables.shared.clone(),
        );
        // A variable that reads what the language of the file has not is not
        // held: the fix is not applicable where it is read.
        let variables = match scope.held_values() {
            Ok(variables) => variables,
            Err(message) => {
                return Err(PluginError::Failed(format!("{id}: fix: {message}")));
            }
        };
        if let Some(error) = builder.failure() {
            return Err(error);
        }
        Ok(json!({ "file": file, "variables": variables }))
    }
}

/// The values of [`EditsFixer::values`] as the CEL runtime reads them.
fn file_values(values: &Value) -> FileValues {
    let file = values.get("file").filter(|f| !f.is_null()).map(cel_var);
    let variables = values
        .get("variables")
        .and_then(Value::as_object)
        .map(|vars| {
            vars.iter()
                .map(|(name, value)| (name.clone(), cel_var(value)))
                .collect()
        })
        .unwrap_or_default();
    FileValues { file, variables }
}
