//! `graph.reach(uses, starts, depth)`: what a list of uses reaches within a
//! depth.
//!
//! Precedent: depth-limited breadth-first reachability, networkx's
//! `single_source_shortest_path_length(G, s, cutoff=d)` and
//! `descendants_at_distance`. Nothing official has it for CEL; it is a
//! function because no CEL expression follows a bounded number of steps over
//! a list without one nested step per level.

use std::collections::VecDeque;

use cel::{
    DeclarationError, Env, ExecutionError,
    common::{
        types::{CelInt, CelList},
        value::Val,
    },
};
use lighthouse_plugin::{Overload, Precedence};

use crate::{Library, function};

const NAME: &str = "graph.reach";

/// The library: reachability over a list of uses.
pub(crate) fn library() -> Library {
    Library::new(
        "graph",
        vec![function(
            NAME,
            None,
            vec![Overload::new(
                &["list<list<int>>", "list<int>", "int"],
                "list<int>",
            )],
            "The indexes reached from the start indexes in at most `depth` steps along a list that holds, per index, the indexes it uses: the starts included, distinct and ascending. Only an index reached in fewer than `depth` steps is expanded. An error for a start or an expanded index outside the list, or a negative depth.",
            "graph.reach([[1], [2], []], [0], 1) == [0, 1]",
            Precedence::Designed,
        )],
        install,
    )
}

/// Registers the overload on `env`.
fn install(env: &mut Env) -> Result<(), DeclarationError> {
    cel::add_overload!(env, fn reach: (CelList, CelList, CelInt) -> Result<CelList>,
        name = "graph.reach")
}

/// `graph.reach([[1], [2], []], [0], 1) == [0, 1]`; O(n + edges).
fn reach(
    uses: &CelList<'_>,
    starts: &CelList<'_>,
    depth: &CelInt,
) -> Result<CelList<'static>, ExecutionError> {
    let depth = *depth.inner();
    if depth < 0 {
        return Err(ExecutionError::function_error(
            NAME,
            "the depth is negative",
        ));
    }
    let uses = rows(uses)?;
    let starts = ints(starts)?;
    let mut steps: Vec<Option<i64>> = vec![None; uses.len()];
    let mut queue = VecDeque::new();
    for start in starts {
        let at = inside(start, uses.len())?;
        if steps[at].is_none() {
            steps[at] = Some(0);
            queue.push_back(at);
        }
    }
    while let Some(at) = queue.pop_front() {
        let Some(taken) = steps[at].filter(|&taken| taken < depth) else {
            continue;
        };
        for &used in &uses[at] {
            let found = inside(used, uses.len())?;
            if steps[found].is_none() {
                steps[found] = Some(taken + 1);
                queue.push_back(found);
            }
        }
    }
    let reached: Vec<Box<dyn Val>> = steps
        .iter()
        .enumerate()
        .filter(|(_, taken)| taken.is_some())
        .map(|(at, _)| {
            Box::new(CelInt::from(i64::try_from(at).unwrap_or(i64::MAX))) as Box<dyn Val>
        })
        .collect();
    Ok(CelList::from(reached))
}

/// The position of an index of the list, or an error of the function.
fn inside(index: i64, size: usize) -> Result<usize, ExecutionError> {
    usize::try_from(index)
        .ok()
        .filter(|&at| at < size)
        .ok_or_else(|| {
            ExecutionError::function_error(
                NAME,
                format!("the index {index} is outside the {size} uses"),
            )
        })
}

/// The lists of ints a list holds.
fn rows(list: &CelList<'_>) -> Result<Vec<Vec<i64>>, ExecutionError> {
    let mut items = Val::as_iterable(list)
        .ok_or_else(|| ExecutionError::function_error(NAME, "the uses are not a list"))?
        .iter();
    let mut rows = Vec::new();
    while let Some(item) = items.next() {
        rows.push(ints(item)?);
    }
    Ok(rows)
}

/// The ints of a list value; anything else in it is an error.
fn ints(list: &dyn Val) -> Result<Vec<i64>, ExecutionError> {
    let list = list
        .as_iterable()
        .ok_or_else(|| ExecutionError::function_error(NAME, "the argument is not a list"))?;
    let mut items = list.iter();
    let mut found = Vec::new();
    while let Some(item) = items.next() {
        let Some(int) = item.downcast_ref::<CelInt>() else {
            return Err(ExecutionError::function_error(
                NAME,
                format!("the list holds ints, not {}", item.get_type().name()),
            ));
        };
        found.push(*int.inner());
    }
    Ok(found)
}
