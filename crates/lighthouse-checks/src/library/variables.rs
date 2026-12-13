//! The variables of a check that have parameters: functions of CEL written in
//! the decision or its pack, such as `group(n)`.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use cel::{Context, ExecutionError, FunctionContext, Program, Value, extractors::Arguments};
use lighthouse_spec::{Env, OBJECT, PARAMS, REQUEST, VARIABLES, Variable};

use super::{Needs, check_calls, libraries_called};
use crate::{Composition, Error, eval::compile_shared};

/// What a function variable reads of its caller's scope: the `params`, the
/// `request` and, through the `variables` root, the variables that read no
/// subject.
const SEEN: [&str; 3] = [PARAMS, REQUEST, VARIABLES];

/// What a block of CEL is: it decides what `request` has for it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The check of a decision.
    Check,
    /// The fix of a decision: `request.finding` exists.
    Fix,
    /// An attribute block: the same for every decision that reads it, so
    /// `request.decision` does not exist.
    Attribute,
}

impl Role {
    /// Whether `request.<field>` exists for the block.
    fn has(self, field: &str) -> bool {
        lighthouse_spec::REQUEST_FIELDS.contains(&field)
            && match field {
                "finding" => self == Self::Fix,
                "decision" => self != Self::Attribute,
                _ => true,
            }
    }
}

/// The variables of a block of CEL, compiled and checked: what the
/// expressions read, and which variables they reach.
pub(crate) struct Variables {
    /// The context with the function variables, which every evaluation extends.
    pub(crate) library: Context<'static, 'static>,
    pub(crate) values: Vec<(String, Arc<Program>)>,
    /// Per value variable, whether it reads nothing of the selected node.
    pub(crate) level: Vec<bool>,
    /// Per value variable, whether it reads nothing of the selected node or of
    /// the finding: it is the same for every finding of one file.
    pub(crate) shared: Vec<bool>,
    /// Per value variable, whether the expressions reach it: the others are
    /// not evaluated.
    pub(crate) used: Vec<bool>,
    /// Whether the expressions, the variables they reach or the functions they
    /// call read the `object`.
    pub(crate) reads_object: bool,
    /// What the expressions, the variables they reach and the functions they
    /// call read of the code model.
    pub(crate) needs: Needs,
    /// The libraries (id and version) whose functions the programs call.
    pub(crate) libraries: BTreeMap<String, String>,
}

impl Variables {
    /// Per variable, whether a file holds its value: it is file-level, and the
    /// run has a file (`per_file`).
    pub(crate) fn held(&self, per_file: bool) -> Vec<bool> {
        self.level.iter().map(|level| *level && per_file).collect()
    }

    /// The place of the value variable `name` among [`values`](Self::values).
    pub(crate) fn index(&self, name: &str) -> Option<usize> {
        self.values
            .iter()
            .position(|(variable, _)| variable == name)
    }
}

/// What [`declare`] made of the variables of a check.
struct Declared<'a> {
    /// The variables that are values.
    values: Vec<&'a Variable>,
    /// The variables that are functions, and their compiled bodies.
    functions: Vec<&'a Variable>,
    bodies: Vec<Arc<Program>>,
}

/// Declares, compiles and checks the `declared` variables of the block `id`
/// whose expressions are `roots`: the functions they call, the roots they read
/// (as `role` allows), the variables they reach, and what they read of the
/// code model, with the `attributes` fields they read as part of it. A
/// function variable that sees what it may not is refused.
pub(crate) fn variables(
    comp: &Composition,
    id: &str,
    declared: &[Variable],
    roots: &[&Program],
    role: Role,
    attributes: BTreeSet<String>,
) -> Result<Variables, Error> {
    let cel = comp.cel();
    let mut library = cel.context();
    let Declared {
        values,
        functions,
        bodies,
    } = declare(cel, id, &mut library, declared)?;
    let values: Vec<(String, Arc<Program>)> = values
        .iter()
        .map(|v| {
            Ok((
                v.name.clone(),
                compile_shared(cel, id, &format!("variable `{}`", v.name), &v.expression)?,
            ))
        })
        .collect::<Result<_, Error>>()?;
    let level: Vec<bool> = tainted(&values, reads_object)
        .into_iter()
        .map(|tainted| !tainted)
        .collect();
    let held = |name: &str| {
        values
            .iter()
            .zip(&level)
            .any(|((variable, _), level)| *level && variable == name)
    };
    check_scope(cel, id, &functions, &bodies, &held)?;
    let read: Vec<&Program> = values
        .iter()
        .map(|(_, program)| program.as_ref())
        .chain(bodies.iter().map(Arc::as_ref))
        .chain(roots.iter().copied())
        .collect();
    check_calls(comp, id, &library, &functions, read.iter().copied())?;
    let names: Vec<&str> = values.iter().map(|(name, _)| name.as_str()).collect();
    check_roots(id, &names, read.iter().copied(), role)?;
    let shared = tainted(&values, |program| {
        reads_object(program)
            || lighthouse_spec::root_reads(program, REQUEST)
                .fields
                .contains("finding")
    })
    .into_iter()
    .map(|tainted| !tainted)
    .collect();
    let (used, called) = reached(&values, &functions, &bodies, roots);
    let reached = read_by(roots, &values, &used, &bodies, &called);
    let object = reached.iter().any(|program| reads_object(program));
    let needs = Needs::reading_attributed(reached, attributes);
    let libraries = libraries_called(comp, read.iter().copied());
    Ok(Variables {
        library,
        values,
        level,
        shared,
        used,
        reads_object: object,
        needs,
        libraries,
    })
}

/// Per variable, whether it reads what `seed` finds in a program: itself, or
/// through a variable that does.
fn tainted(values: &[(String, Arc<Program>)], seed: impl Fn(&Program) -> bool) -> Vec<bool> {
    let mut found: Vec<&str> = Vec::new();
    values
        .iter()
        .map(|(name, program)| {
            let tainted = seed(program)
                || lighthouse_spec::variable_reads(program)
                    .iter()
                    .any(|read| found.contains(&read.as_str()));
            if tainted {
                found.push(name);
            }
            tainted
        })
        .collect()
}

/// Whether `program` reads the `object`.
fn reads_object(program: &Program) -> bool {
    lighthouse_spec::program_identifiers(program).contains(OBJECT)
}

/// Declares the variables that have parameters as functions of `context`, and
/// gives the others, with the compiled bodies of the functions. A function sees the `params` and the `request` of its
/// caller, besides its arguments.
fn declare<'a>(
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
fn check_scope(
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
fn check_roots<'p>(
    id: &str,
    names: &[&str],
    programs: impl IntoIterator<Item = &'p Program>,
    role: Role,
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
        if let Some(field) = request.fields.iter().find(|f| !role.has(f)) {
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
fn reached(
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
fn read_by<'p>(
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
