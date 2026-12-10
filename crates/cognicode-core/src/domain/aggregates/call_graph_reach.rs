//! The reverse-cone query of the call graph: which symbols reach a target,
//! and by which shortest path, answered in one breadth-first pass.

use std::collections::{HashMap, VecDeque};

use super::call_graph::{CallGraph, SymbolId};

impl CallGraph {
    /// Every symbol that reaches `target`, with the shortest path from it.
    ///
    /// One breadth-first pass over the reverse edges answers what
    /// [`CallGraph::find_path_with_max_depth`] answers one source at a time:
    /// for each symbol `s` in the result, the path is the shortest one the
    /// graph holds from `s` to `target`. It starts at `s`, ends at `target`,
    /// every two consecutive symbols are joined by an edge the graph holds,
    /// and no symbol appears twice.
    ///
    /// `max_depth` bounds the path in edges, as in `find_path_with_max_depth`:
    /// 0 means no limit, and a path of exactly `max_depth` edges is returned
    /// while a longer one is not.
    ///
    /// `target` itself is not in the result, not even when a cycle leads back
    /// to it. A `target` the graph does not hold reaches nothing.
    pub fn find_reaching_paths(
        &self,
        target: &SymbolId,
        max_depth: usize,
    ) -> HashMap<SymbolId, Vec<SymbolId>> {
        // For each symbol met, the next hop towards the target: the symbol
        // it was discovered from. Reading it forwards gives the path.
        let mut next_hop: HashMap<SymbolId, SymbolId> = HashMap::new();
        let mut frontier = VecDeque::from([(target.clone(), 0usize)]);

        while let Some((current, depth)) = frontier.pop_front() {
            if max_depth > 0 && depth >= max_depth {
                continue;
            }
            for dependent in self.dependents(&current) {
                if dependent == target || next_hop.contains_key(dependent) {
                    continue;
                }
                next_hop.insert(dependent.clone(), current.clone());
                frontier.push_back((dependent.clone(), depth + 1));
            }
        }

        next_hop
            .keys()
            .map(|source| {
                let mut path = vec![source.clone()];
                let mut step = source;
                while let Some(next) = next_hop.get(step) {
                    path.push(next.clone());
                    step = next;
                }
                (source.clone(), path)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::aggregates::Symbol;
    use crate::domain::value_objects::{DependencyType, Location, SymbolKind};

    /// Diamonds, a long detour, a cycle through the target and a symbol
    /// that does not reach it.
    fn graph() -> (CallGraph, Vec<SymbolId>) {
        let mut graph = CallGraph::new();
        let ids: Vec<SymbolId> = ["a", "b", "c", "d", "e", "f", "g", "t", "x"]
            .iter()
            .enumerate()
            .map(|(i, name)| {
                graph.add_symbol(Symbol::new(
                    *name,
                    SymbolKind::Function,
                    Location::new("test.rs", i as u32 + 1, 1),
                ))
            })
            .collect();
        let [a, b, c, d, e, f, g, t, x] = &ids[..] else {
            unreachable!()
        };
        for (from, to) in [
            (a, b),
            (a, c),
            (b, d),
            (c, d),
            (d, t),
            (e, a),
            (e, t),
            (f, e),
            (t, f),
            (g, g),
            (g, f),
            (t, x),
        ] {
            graph
                .add_dependency(from, to, DependencyType::Calls)
                .unwrap();
        }
        (graph, ids)
    }

    #[test]
    fn each_path_is_a_real_shortest_chain_of_edges() {
        let (graph, ids) = graph();
        let t = &ids[7];
        let reached = graph.find_reaching_paths(t, 0);

        assert!(!reached.contains_key(t), "the target is not its own source");
        assert!(!reached.contains_key(&ids[8]), "x is only reached from t");
        assert_eq!(reached.len(), 7);
        for (source, path) in &reached {
            assert_eq!(path.first(), Some(source));
            assert_eq!(path.last(), Some(t));
            for pair in path.windows(2) {
                assert!(
                    graph
                        .dependencies(&pair[0])
                        .any(|(next, _)| next == &pair[1]),
                    "{:?} -> {:?} is not an edge",
                    pair[0],
                    pair[1]
                );
            }
            let mut unique = path.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), path.len(), "no symbol appears twice");
            let shortest = graph.find_path(source, t).expect("it reaches the target");
            assert_eq!(path.len(), shortest.len(), "shortest for {source:?}");
        }
    }

    #[test]
    fn the_depth_limit_counts_edges_like_find_path() {
        let (graph, ids) = graph();
        let t = &ids[7];
        for max_depth in 1..=5 {
            let reached = graph.find_reaching_paths(t, max_depth);
            for id in &ids {
                let expected = graph.find_path_with_max_depth(id, t, max_depth);
                let expected = expected.filter(|_| id != t).map(|p| p.len());
                assert_eq!(
                    reached.get(id).map(Vec::len),
                    expected,
                    "{id:?} at depth {max_depth}"
                );
            }
        }
    }

    #[test]
    fn a_missing_target_reaches_nothing() {
        let (graph, _) = graph();
        assert!(
            graph
                .find_reaching_paths(&SymbolId::new("nope:0:0"), 0)
                .is_empty()
        );
    }
}
