//! Components and cycles over a directed graph of dense node indexes.

use lighthouse_model::graph::Graph;

#[test]
fn graph_cycles_lists_components_of_two_or_more_in_the_order_of_their_first_nodes() {
    let graph = Graph::new(6, [(2, 3), (3, 2), (0, 1), (1, 0), (4, 4), (4, 5)]);

    assert_eq!(graph.cycles(), [vec![0, 1], vec![2, 3]]);
    assert!(Graph::new(2, [(0, 1)]).cycles().is_empty());
}

#[test]
fn graph_components_numbers_sinks_first_and_survives_a_deep_graph() {
    let (scc, count) = Graph::new(3, [(0, 1), (1, 0), (1, 2)]).components();
    assert_eq!((scc, count), (vec![1, 1, 0], 2));

    let depth = 200_000;
    let path = (0..depth - 1).map(|at| (at, at + 1));
    let (scc, count) = Graph::new(depth as usize, path).components();
    assert_eq!(count, depth as usize);
    assert_eq!(scc[0], depth - 1);
}
