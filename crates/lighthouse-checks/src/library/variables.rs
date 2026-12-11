//! The variables of a check that have parameters: functions of CEL written in
//! the decision or its pack, such as `group(n)`.

use std::sync::Arc;

use cel::{Context, ExecutionError, FunctionContext, Program, Value, extractors::Arguments};
use lighthouse_spec::{Env, PARAMS, REQUEST, VARIABLES, Variable};

use crate::{Error, eval::compile_shared};

/// What a function variable reads of its caller's scope: the `params`, the
/// `request` and, through the `variables` root, the variables that read no
/// subject.
const SEEN: [&str; 3] = [PARAMS, REQUEST, VARIABLES];

/// What [`declare`] made of the variables of a check.
pub(crate) struct Declared<'a> {
    /// The variables that are values.
    pub(crate) values: Vec<&'a Variable>,
    /// The variables that are functions, and their compiled bodies.
    pub(crate) functions: Vec<&'a Variable>,
    pub(crate) bodies: Vec<Arc<Program>>,
}

/// Declares the variables that have parameters as functions of `context`, and
/// gives the others, with the compiled bodies of the functions. A function sees the `params` and the `request` of its
/// caller, besides its arguments.
pub(crate) fn declare<'a>(
    cel: &Env,
    id: &str,
    context: &mut Context<'static, 'static>,
    variables: &'a [Variable],
) -> Result<Declared<'a>, Error> {
    let mut values = Vec::new();
    let mut functions = Vec::new();
    let mut bodies = Vec::new();
    for variable in variables {
        if variable.params.is_empty() {
            values.push(variable);
            continue;
        }
        let body = compile_shared(
            cel,
            id,
            &format!("variable `{}`", variable.name),
            &variable.expression,
        )?;
        context
            .add_function(&variable.name, call(variable.params.clone(), body.clone()))
            .map_err(|e| Error::invalid(id, format!("variable `{}`: {e}", variable.name)))?;
        functions.push(variable);
        bodies.push(body);
    }
    Ok(Declared {
        values,
        functions,
        bodies,
    })
}

/// Refuses a function variable whose body reads anything but its parameters,
/// `params`, `request`, or a variable of `shared` (the file-level ones): a
/// function does not see the variable of whoever calls it.
pub(crate) fn check_scope(
    cel: &Env,
    id: &str,
    functions: &[&Variable],
    bodies: &[Arc<Program>],
    shared: &dyn Fn(&str) -> bool,
) -> Result<(), Error> {
    for (variable, body) in functions.iter().zip(bodies) {
        let unseen = lighthouse_spec::free_variables(cel, body)
            .into_iter()
            .filter(|name| !variable.params.contains(name) && !SEEN.contains(&name.as_str()))
            .chain(
                lighthouse_spec::variable_reads(body)
                    .into_iter()
                    .filter(|name| !shared(name)),
            )
            .next();
        if let Some(name) = unseen {
            return Err(Error::invalid(
                id,
                format!(
                    "variable `{}`: `{name}` is not a parameter, `params`, `request` or a file-level variable; a function sees only those",
                    variable.name
                ),
            ));
        }
    }
    Ok(())
}

/// Refuses the programs that read `variables` or `request` in a way that has
/// no meaning: `variables` whole or by a computed key, a variable that `names`
/// does not declare, and a field `request` has not (`finding` only for a fix).
pub(crate) fn check_roots<'p>(
    id: &str,
    names: &[&str],
    programs: impl IntoIterator<Item = &'p Program>,
    fix: bool,
) -> Result<(), Error> {
    for program in programs {
        let variables = lighthouse_spec::root_reads(program, VARIABLES);
        if variables.whole {
            return Err(Error::invalid(
                id,
                "`variables` is read as a whole or by a computed key; read one variable, `variables.<name>`",
            ));
        }
        if let Some(name) = variables
            .fields
            .iter()
            .find(|n| !names.contains(&n.as_str()))
        {
            return Err(Error::invalid(
                id,
                format!("`variables.{name}` is not a variable of the check"),
            ));
        }
        let request = lighthouse_spec::root_reads(program, REQUEST);
        if request.whole {
            return Err(Error::invalid(
                id,
                "`request` is read as a whole or by a computed key; read one of its fields",
            ));
        }
        let known = |field: &str| {
            lighthouse_spec::REQUEST_FIELDS.contains(&field) && (fix || field != "finding")
        };
        if let Some(field) = request.fields.iter().find(|f| !known(f)) {
            return Err(Error::invalid(
                id,
                format!("`request.{field}` is not part of the request"),
            ));
        }
    }
    Ok(())
}

/// Per value variable, whether `roots` read it: by name, through another
/// variable it is read by, or through a function variable they call; and per
/// function variable, whether they call it. A variable that nothing reads is
/// not evaluated, and what only it reads is not asked of the code.
pub(crate) fn reached(
    values: &[(String, Arc<Program>)],
    functions: &[&Variable],
    bodies: &[Arc<Program>],
    roots: &[&Program],
) -> (Vec<bool>, Vec<bool>) {
    let mut used = vec![false; values.len()];
    let mut called = vec![false; functions.len()];
    let mut pending: Vec<&Program> = roots.to_vec();
    while let Some(program) = pending.pop() {
        for name in lighthouse_spec::variable_reads(program) {
            if let Some(at) = values.iter().position(|(n, _)| *n == name)
                && !std::mem::replace(&mut used[at], true)
            {
                pending.push(values[at].1.as_ref());
            }
        }
        for name in lighthouse_spec::program_identifiers(program) {
            if let Some(at) = functions.iter().position(|f| f.name == name)
                && !std::mem::replace(&mut called[at], true)
            {
                pending.push(bodies[at].as_ref());
            }
        }
    }
    (used, called)
}

/// The programs the code reads: `roots`, the value variables `used` and the
/// function bodies `called`.
pub(crate) fn read_by<'p>(
    roots: &[&'p Program],
    values: &'p [(String, Arc<Program>)],
    used: &[bool],
    bodies: &'p [Arc<Program>],
    called: &[bool],
) -> Vec<&'p Program> {
    let values = values.iter().map(|(_, program)| program);
    roots
        .iter()
        .copied()
        .chain(
            values
                .zip(used)
                .filter(|(_, used)| **used)
                .map(|(p, _)| p.as_ref()),
        )
        .chain(
            bodies
                .iter()
                .zip(called)
                .filter(|(_, called)| **called)
                .map(|(body, _)| body.as_ref()),
        )
        .collect()
}

fn call(
    params: Vec<String>,
    body: Arc<Program>,
) -> impl Fn(&FunctionContext, Arguments) -> Result<Value, ExecutionError> + Send + Sync + 'static {
    move |ftx: &FunctionContext, Arguments(args): Arguments| {
        if args.len() != params.len() {
            return Err(ExecutionError::invalid_argument_count(
                params.len(),
                args.len(),
            ));
        }
        let mut scope = ftx.ptx.new_inner_scope();
        for (param, arg) in params.iter().zip(args.iter()) {
            scope.add_variable_from_value(param.clone(), arg.clone());
        }
        body.execute(&scope)
    }
}
