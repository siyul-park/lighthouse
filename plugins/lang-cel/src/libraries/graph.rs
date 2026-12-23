//! `graph.reach(uses, starts, depth)`: what a list of uses reaches within a
//! depth, and `graph.scc(uses)`: the cycles of the list.
//!
//! Precedent: depth-limited breadth-first reachability, networkx's
//! `single_source_shortest_path_length(G, s, cutoff=d)` and
//! `descendants_at_distance`; the strongly connected components of Tarjan,
//! "Depth-first search and linear graph algorithms", SIAM J. Comput. 1(2),
//! 1972, with networkx's `strongly_connected_components` and `simple_cycles`,
//! which treat a self-loop as a cycle. Nothing official has them for CEL; they
//! are functions because no CEL expression follows a bounded number of steps,
//! or finds the cycles, over a list without one nested step per level.

use std::collections::{HashMap, HashSet, VecDeque};

use cel::{
    DeclarationError, Env, ExecutionError,
    common::{
        types::{CelInt, CelList, CelString},
        value::Val,
    },
};
use lighthouse_model::graph::Graph;
use lighthouse_plugin::{Overload, Precedence};

use crate::{Library, function};

const REACH: &str = "graph.reach";
const SCC: &str = "graph.scc";
const DOMINATED: &str = "graph.dominated";

/// The library: reachability and cycles over a list of uses.
pub(crate) fn library() -> Library {
    Library::versioned(
        "graph",
        "0.2.0",
        vec![
            function(
                REACH,
                None,
                vec![Overload::new(
                    &["list<list<int>>", "list<int>", "int"],
                    "list<int>",
                )],
                "The indexes reached from the start indexes in at most `depth` steps along a list that holds, per index, the indexes it uses: the starts included, distinct and ascending. Only an index reached in fewer than `depth` steps is expanded. Errors on a start or a reached index outside the list, or a negative depth.",
                "graph.reach([[1], [2], []], [0], 1) == [0, 1]",
                Precedence::Designed,
            ),
            function(
                SCC,
                None,
                vec![Overload::new(&["list<list<int>>"], "list<list<int>>")],
                "The cycles of a graph given as a list that holds, per index, the indexes it uses: the strongly connected components of two indexes or more, and an index that uses itself alone. Each component lists its indexes ascending and the components are ordered by their first index; repeated uses are ignored. Errors on a used index outside the list.",
                "graph.scc([[1], [0], [2], []]) == [[0, 1], [2]]",
                Precedence::Designed,
            ),
            function(
                DOMINATED,
                None,
                vec![Overload::new(
                    &["list<list<string>>", "list<string>"],
                    "list<string>",
                )],
                "The names reached from the names `by` that no name outside that reach leads to, except through `by`, in the order the edges first lead to them. The graph is given by its edges, each `[from, to]`. The names `by` are not listed. Errors on an edge that is not two names.",
                "graph.dominated([['a', 'b'], ['b', 'c'], ['a', 'd'], ['e', 'd']], ['a']) == ['b', 'c']",
                Precedence::Designed,
            ),
        ],
        install,
    )
}

/// Registers the overload on `env`.
fn install(env: &mut Env) -> Result<(), DeclarationError> {
    cel::add_overload!(env, fn reach: (CelList, CelList, CelInt) -> Result<CelList>,
        name = "graph.reach")?;
    cel::add_overload!(env, fn scc: (CelList) -> Result<CelList>, name = "graph.scc")?;
    cel::add_overload!(env, fn dominated: (CelList, CelList) -> Result<CelList>,
        name = "graph.dominated")
}

/// `graph.dominated([['a', 'b'], ['a', 'c'], ['d', 'c']], ['a']) == ['b']`; O(edges).
fn dominated(edges: &CelList<'_>, by: &CelList<'_>) -> Result<CelList<'static>, ExecutionError> {
    let by: HashSet<&str> = names(by)?.into_iter().collect();
    let mut leads: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut led_to = HashSet::new();
    let mut order = Vec::new();
    for edge in edges.inner() {
        let [from, to] = names(edge.as_ref())?[..] else {
            return Err(ExecutionError::function_error(
                DOMINATED,
                "an edge is two names",
            ));
        };
        leads.entry(from).or_default().push(to);
        if led_to.insert(to) {
            order.push(to);
        }
    }
    let reach = walk(&leads, by.iter().copied().collect(), &HashSet::new());
    let outside = leads
        .keys()
        .copied()
        .filter(|name| !reach.contains(name))
        .collect();
    let shared = walk(&leads, outside, &by);
    let found: Vec<Box<dyn Val>> = order
        .into_iter()
        .filter(|name| reach.contains(name) && !shared.contains(name) && !by.contains(name))
        .map(|name| Box::new(CelString::from(name.to_owned())) as Box<dyn Val>)
        .collect();
    Ok(CelList::from(found))
}

/// The names a walk from `next` along `leads` reaches, never entering `past`.
fn walk<'a>(
    leads: &HashMap<&'a str, Vec<&'a str>>,
    mut next: Vec<&'a str>,
    past: &HashSet<&str>,
) -> HashSet<&'a str> {
    let mut reached = HashSet::new();
    while let Some(name) = next.pop() {
        if !past.contains(name) && reached.insert(name) {
            next.extend(leads.get(name).into_iter().flatten());
        }
    }
    reached
}

/// The names of a list value; anything else in it is an error.
fn names(list: &dyn Val) -> Result<Vec<&str>, ExecutionError> {
    let error = || ExecutionError::function_error(DOMINATED, "the argument is not a list of names");
    let mut items = list.as_iterable().ok_or_else(error)?.iter();
    let mut found = Vec::new();
    while let Some(item) = items.next() {
        found.push(item.downcast_ref::<CelString>().ok_or_else(error)?.inner());
    }
    Ok(found)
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
            REACH,
            "the depth is negative",
        ));
    }
    let uses = rows(REACH, uses)?;
    let starts = ints(REACH, starts)?;
    let mut steps: Vec<Option<i64>> = vec![None; uses.len()];
    let mut queue = VecDeque::new();
    for start in starts {
        let at = inside(REACH, start, uses.len())?;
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
            let found = inside(REACH, used, uses.len())?;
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

/// `graph.scc([[1], [0], [2], []]) == [[0, 1], [2]]`; O(n + edges).
fn scc(uses: &CelList<'_>) -> Result<CelList<'static>, ExecutionError> {
    let uses = rows(SCC, uses)?;
    let size = uses.len();
    let mut edges = Vec::new();
    let mut selfish = Vec::new();
    for (from, row) in uses.iter().enumerate() {
        for &used in row {
            let to = inside(SCC, used, size)?;
            if to == from {
                selfish.push(from);
            } else {
                edges.push((index(from), index(to)));
            }
        }
    }
    let mut cycles = Graph::new(size, edges).cycles();
    for at in selfish {
        let at = index(at);
        if !cycles.iter().any(|cycle| cycle.contains(&at)) {
            cycles.push(vec![at]);
        }
    }
    cycles.sort();
    let found: Vec<Box<dyn Val>> = cycles
        .into_iter()
        .map(|cycle| {
            let nodes: Vec<Box<dyn Val>> = cycle
                .into_iter()
                .map(|at| Box::new(CelInt::from(i64::from(at))) as Box<dyn Val>)
                .collect();
            Box::new(CelList::from(nodes)) as Box<dyn Val>
        })
        .collect();
    Ok(CelList::from(found))
}

/// A position of the list as a node of the graph.
fn index(at: usize) -> u32 {
    u32::try_from(at).unwrap_or(u32::MAX)
}

/// The position of an index of the list, or an error of the function.
fn inside(function: &str, index: i64, size: usize) -> Result<usize, ExecutionError> {
    usize::try_from(index)
        .ok()
        .filter(|&at| at < size)
        .ok_or_else(|| {
            ExecutionError::function_error(
                function,
                format!("the index {index} is outside the {size} uses"),
            )
        })
}

/// The lists of ints a list holds.
fn rows(function: &str, list: &CelList<'_>) -> Result<Vec<Vec<i64>>, ExecutionError> {
    let mut items = Val::as_iterable(list)
        .ok_or_else(|| ExecutionError::function_error(function, "the uses are not a list"))?
        .iter();
    let mut rows = Vec::new();
    while let Some(item) = items.next() {
        rows.push(ints(function, item)?);
    }
    Ok(rows)
}

/// The ints of a list value; anything else in it is an error.
fn ints(function: &str, list: &dyn Val) -> Result<Vec<i64>, ExecutionError> {
    let list = list
        .as_iterable()
        .ok_or_else(|| ExecutionError::function_error(function, "the argument is not a list"))?;
    let mut items = list.iter();
    let mut found = Vec::new();
    while let Some(item) = items.next() {
        let Some(int) = item.downcast_ref::<CelInt>() else {
            return Err(ExecutionError::function_error(
                function,
                format!("the list holds ints, not {}", item.get_type().name()),
            ));
        };
        found.push(*int.inner());
    }
    Ok(found)
}
