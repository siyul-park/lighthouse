//! The variables of a block of CEL: named values, compiled and checked.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use cel::Context;
use lighthouse_spec::{OBJECT, SharedProgram, Variable};

use super::{Absent, Needs, check_calls, libraries_called, needs::MAX_HOPS};
use crate::{Composition, Error, eval::compile};

/// What a block of CEL is: it decides what `request` has for it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The check of a rule.
    Check,
    /// The fix of a rule: `request.finding` exists.
    Fix,
    /// An attribute block: the same for every rule that reads it, so
    /// `request.rule` does not exist.
    Attribute,
}

impl Role {
    /// Whether `request.<field>` exists for the block.
    fn has(self, field: &str) -> bool {
        lighthouse_spec::REQUEST_FIELDS.contains(&field)
            && match field {
                "finding" => self == Self::Fix,
                "rule" => self != Self::Attribute,
                _ => true,
            }
    }
}

/// The variables of a block of CEL, compiled and checked: what the
/// expressions read, and which variables they reach.
pub(crate) struct Variables {
    /// The base context of the block, which every evaluation extends.
    pub(crate) library: Context<'static, 'static>,
    pub(crate) values: Vec<(String, Arc<SharedProgram>)>,
    /// Per value variable, whether it reads nothing of the selected node.
    pub(crate) level: Vec<bool>,
    /// Per value variable, whether it reads nothing of the selected node or of
    /// the finding: it is the same for every finding of one file.
    pub(crate) shared: Vec<bool>,
    /// Per value variable, whether the expressions reach it: the others are
    /// not evaluated.
    pub(crate) used: Vec<bool>,
    /// Whether the expressions and the variables they reach read nothing of the
    /// selected node or of the finding: what they give is the same for every
    /// finding of one file.
    pub(crate) per_file: bool,
    /// Whether the expressions or the variables they reach read the `object`.
    pub(crate) reads_object: bool,
    /// What the expressions and the variables they reach read of the code
    /// model.
    pub(crate) needs: Needs,
    /// The libraries (id and version) whose functions the programs call.
    pub(crate) libraries: BTreeMap<String, String>,
    /// What a read may find missing because of the language of its subject.
    pub(crate) absent: Absent,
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

/// Compiles and checks the `declared` variables of the block `id` whose
/// expressions are `roots`: the functions they call, the roots they read (as
/// `role` allows), the variables they reach, and what they read of the code
/// model, with the `attributes` fields they read as part of it.
pub(crate) fn variables(
    comp: &Composition,
    id: &str,
    declared: &[Variable],
    roots: &[&SharedProgram],
    role: Role,
    attributes: BTreeSet<String>,
) -> Result<Variables, Error> {
    let cel = comp.cel();
    let library = cel.context();
    let values: Vec<(String, Arc<SharedProgram>)> = declared
        .iter()
        .map(|v| {
            Ok((
                v.name.clone(),
                compile(cel, id, &format!("variable `{}`", v.name), &v.expression)?,
            ))
        })
        .collect::<Result<_, Error>>()?;
    let level: Vec<bool> = tainted(&values, |program| {
        reads_object(program) || reads_module(program)
    })
    .into_iter()
    .map(|tainted| !tainted)
    .collect();
    let read: Vec<&SharedProgram> = values
        .iter()
        .map(|(_, program)| program.as_ref())
        .chain(roots.iter().copied())
        .collect();
    check_calls(comp, id, &library, programs(&read))?;
    let names: Vec<&str> = values.iter().map(|(name, _)| name.as_str()).collect();
    check_roots(id, &names, &read, role)?;
    let shared = tainted(&values, reads_finding_or_node)
        .into_iter()
        .map(|tainted| !tainted)
        .collect();
    let used = reached(&values, roots);
    let reached = read_by(roots, &values, &used);
    let object = reached.iter().any(|program| reads_object(program));
    let per_file = !reached.iter().any(|program| reads_finding_or_node(program));
    let absent = Absent::new(cel.natives(), attributes.clone());
    let needs = Needs::natives(cel).reading_attributed(programs(&reached), attributes);
    if needs.hops() > MAX_HOPS {
        return Err(Error::invalid(
            id,
            format!(
                "reads related nodes {} deep; at most {MAX_HOPS}",
                needs.hops()
            ),
        ));
    }
    let libraries = libraries_called(comp, programs(&read));
    Ok(Variables {
        library,
        values,
        level,
        shared,
        used,
        per_file,
        reads_object: object,
        needs,
        libraries,
        absent,
    })
}

/// Per variable, whether it reads what `seed` finds in a program: itself, or
/// through a variable that does.
fn tainted(
    values: &[(String, Arc<SharedProgram>)],
    seed: impl Fn(&SharedProgram) -> bool,
) -> Vec<bool> {
    let mut found: Vec<&str> = Vec::new();
    values
        .iter()
        .map(|(name, program)| {
            let tainted = seed(program)
                || program
                    .variables()
                    .fields
                    .iter()
                    .any(|read| found.contains(&read.as_str()));
            if tainted {
                found.push(name);
            }
            tainted
        })
        .collect()
}

/// The programs of `compiled`, as what reads a program takes them.
fn programs<'p>(compiled: &[&'p SharedProgram]) -> impl Iterator<Item = &'p cel::Program> {
    compiled.iter().map(|compiled| &***compiled)
}

/// Whether the program reads the selected node or the finding.
fn reads_finding_or_node(program: &SharedProgram) -> bool {
    reads_object(program) || reads_module(program) || program.request().fields.contains("finding")
}

/// Whether the program reads `request.module`: the module of the node
/// judged, not of the file.
fn reads_module(program: &SharedProgram) -> bool {
    program.request().fields.contains("module")
}

/// Whether `program` reads the `object`.
fn reads_object(program: &SharedProgram) -> bool {
    program.identifiers().contains(OBJECT)
}

/// Refuses the programs that read `variables` or `request` in a way that has
/// no meaning: `variables` whole or by a computed key, a variable that `names`
/// does not declare, and a field `request` has not (`finding` only for a fix).
fn check_roots(id: &str, names: &[&str], read: &[&SharedProgram], role: Role) -> Result<(), Error> {
    for program in read {
        let variables = program.variables();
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
        let request = program.request();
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

/// Per value variable, whether `roots` read it: by name, or through another
/// variable it is read by. A variable that nothing reads is not evaluated, and
/// what only it reads is not asked of the code.
fn reached(values: &[(String, Arc<SharedProgram>)], roots: &[&SharedProgram]) -> Vec<bool> {
    let mut used = vec![false; values.len()];
    let mut pending: Vec<&SharedProgram> = roots.to_vec();
    while let Some(program) = pending.pop() {
        for name in &program.variables().fields {
            if let Some(at) = values.iter().position(|(n, _)| n == name)
                && !std::mem::replace(&mut used[at], true)
            {
                pending.push(values[at].1.as_ref());
            }
        }
    }
    used
}

/// The programs the code reads: `roots` and the value variables `used`.
fn read_by<'p>(
    roots: &[&'p SharedProgram],
    values: &'p [(String, Arc<SharedProgram>)],
    used: &[bool],
) -> Vec<&'p SharedProgram> {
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
        .collect()
}
