//! Strongly connected components of a directed graph of dense `u32` node
//! indexes (Tarjan, iterative, for graphs as deep as the symbols of a project).

/// Not visited yet, not in a component yet.
const NONE: u32 = u32::MAX;

/// A directed graph without parallel edges or self-loops.
pub struct Graph {
    succ: Vec<Vec<u32>>,
}

impl Graph {
    /// The graph of `nodes` nodes, numbered `0..nodes`, with the given `(from, to)`
    /// edges. Self-loops and repeated edges are dropped; an edge to a node
    /// outside `0..nodes` is a caller error and panics.
    pub fn new(nodes: usize, edges: impl IntoIterator<Item = (u32, u32)>) -> Self {
        let mut succ = vec![Vec::new(); nodes];
        for (from, to) in edges.into_iter().filter(|(from, to)| from != to) {
            succ[from as usize].push(to);
        }
        for list in &mut succ {
            list.sort_unstable();
            list.dedup();
        }
        Self { succ }
    }

    /// The cycles: the components of two nodes or more, each with its nodes
    /// ascending, in the order of their first nodes.
    pub fn cycles(&self) -> Vec<Vec<u32>> {
        let (scc, count) = self.components();
        let mut members = vec![Vec::new(); count];
        for (v, &c) in (0..).zip(&scc) {
            members[c as usize].push(v);
        }
        members.retain(|m| m.len() > 1);
        members.sort();
        members
    }

    /// The component of each node and the number of components, numbered in
    /// the order Tarjan completes them: every edge leaves a component for a
    /// lower one.
    pub fn components(&self) -> (Vec<u32>, usize) {
        let mut walk = Walk::new(&self.succ);
        for root in 0..self.succ.len() as u32 {
            if walk.index[root as usize] == NONE {
                walk.from(root);
            }
        }
        (walk.scc, walk.count as usize)
    }
}

/// Tarjan's walk, with the stack of calls kept apart so that its depth is not
/// that of the graph.
struct Walk<'g> {
    succ: &'g [Vec<u32>],
    index: Vec<u32>,
    low: Vec<u32>,
    scc: Vec<u32>,
    open: Vec<u32>,
    next: u32,
    count: u32,
}

impl<'g> Walk<'g> {
    fn new(succ: &'g [Vec<u32>]) -> Self {
        let n = succ.len();
        Self {
            succ,
            index: vec![NONE; n],
            low: vec![0; n],
            scc: vec![NONE; n],
            open: Vec::new(),
            next: 0,
            count: 0,
        }
    }

    /// Visits what `root` leads to, completing components as it goes.
    fn from(&mut self, root: u32) {
        self.enter(root);
        let mut calls = vec![(root, 0)];
        while let Some(frame) = calls.last_mut() {
            let (v, at) = *frame;
            frame.1 += 1;
            match self.succ[v as usize].get(at) {
                Some(&w) if self.index[w as usize] == NONE => {
                    self.enter(w);
                    calls.push((w, 0));
                }
                Some(&w) if self.scc[w as usize] == NONE => {
                    self.low[v as usize] = self.low[v as usize].min(self.index[w as usize]);
                }
                Some(_) => {}
                None => {
                    calls.pop();
                    self.leave(v);
                    if let Some(&(parent, _)) = calls.last() {
                        self.low[parent as usize] =
                            self.low[parent as usize].min(self.low[v as usize]);
                    }
                }
            }
        }
    }

    fn enter(&mut self, v: u32) {
        self.index[v as usize] = self.next;
        self.low[v as usize] = self.next;
        self.next += 1;
        self.open.push(v);
    }

    /// Completes the component of `v` when it is the first of it visited.
    fn leave(&mut self, v: u32) {
        if self.low[v as usize] != self.index[v as usize] {
            return;
        }
        while let Some(w) = self.open.pop() {
            self.scc[w as usize] = self.count;
            if w == v {
                break;
            }
        }
        self.count += 1;
    }
}
