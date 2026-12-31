//! Greedy best-first search ([`Gbfs`]): always expands the state that looks closest to the
//! goal.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use rustc_hash::FxHashSet;

use crate::error::MiniplanError;
use crate::search::outcome::{Budget, Trail};
use crate::search::successors::SuccessorIndex;
use crate::search::{HValue, Planner, SearchLimits, SearchOutcome, SearchStats};
use crate::search::{Heuristic, PreparedHeuristic};
use crate::task::{State, Task};

/// An open GBFS node. Ordered by [`GbfsNode::h_score`] only, smallest first.
#[derive(Debug, Clone)]
struct GbfsNode {
    /// The heuristic estimate from [`GbfsNode::state`] to the goal.
    h_score: HValue,
    /// The state this node stands for.
    state: State,
    /// The number of this node in the search's [`Trail`].
    node: usize,
}

impl PartialEq for GbfsNode {
    fn eq(&self, other: &Self) -> bool {
        self.h_score == other.h_score
    }
}

impl Eq for GbfsNode {}

impl PartialOrd for GbfsNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for GbfsNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .h_score
            .0
            .partial_cmp(&self.h_score.0)
            .unwrap_or(Ordering::Equal)
    }
}

/// Greedy best-first search with a pluggable heuristic.
///
/// Expands the node with the lowest heuristic value `h`, ignoring path cost.
/// Fast but does not guarantee optimality.
///
/// # Examples
///
/// ```
/// use miniplan::search::{Gbfs, Planner};
/// use miniplan::heuristic::HFF;
///
/// let planner = Gbfs::new(Box::new(HFF));
/// assert_eq!(planner.name(), "gbfs");
/// ```
pub struct Gbfs {
    /// Estimates the cost from a state to the goal; the only ordering criterion.
    heuristic: Box<dyn Heuristic>,
}

impl Gbfs {
    /// Create a new GBFS planner with the given heuristic.
    #[must_use]
    pub fn new(heuristic: Box<dyn Heuristic>) -> Self {
        Gbfs { heuristic }
    }

    /// The successors of `node` that are not closed yet, recording their links in `trail`.
    /// `estimate` and `index` belong to the task. States the heuristic calls dead ends are dropped.
    fn successors(
        estimate: &PreparedHeuristic<'_>,
        index: &SuccessorIndex<'_>,
        node: &GbfsNode,
        closed: &FxHashSet<State>,
        trail: &mut Trail,
    ) -> Vec<GbfsNode> {
        let mut successors = Vec::new();
        for op in index.applicable(&node.state) {
            let next = index.task.successor(&node.state, op);
            if closed.contains(&next) {
                continue;
            }

            let h = estimate(&next);
            if h == HValue::INFINITY {
                continue;
            }

            successors.push(GbfsNode {
                h_score: h,
                state: next,
                node: trail.record(node.node, op.id),
            });
        }

        successors
    }
}

impl Planner for Gbfs {
    fn name(&self) -> &'static str {
        "gbfs"
    }

    fn describe(&self) -> &'static str {
        "Greedy best-first search"
    }

    /// Runs greedy best-first search on `task`. Never fails.
    fn solve(
        &mut self,
        task: &Task,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let budget = Budget::start(limits);
        let index = SuccessorIndex::new(task);
        let estimate = self.heuristic.prepare(task);
        let mut stats = SearchStats::default();
        let mut open = BinaryHeap::new();
        let mut closed = FxHashSet::default();
        let mut trail = Trail::default();

        let init_h = estimate(&task.init);
        if init_h == HValue::INFINITY {
            return Ok(budget.unsolvable(stats));
        }

        open.push(GbfsNode {
            h_score: init_h,
            state: task.init.clone(),
            node: Trail::ROOT,
        });

        while let Some(node) = open.pop() {
            if !closed.insert(node.state.clone()) {
                continue;
            }

            stats.nodes_expanded += 1;
            if node.state.satisfies(&task.goal_pos, &task.goal_neg) {
                return Ok(budget.plan(trail.plan(node.node, task), stats));
            }

            if budget.exhausted(&stats) {
                return Ok(budget.limit_reached(stats));
            }

            for successor in Self::successors(&estimate, &index, &node, &closed, &mut trail) {
                stats.nodes_generated += 1;
                open.push(successor);
            }
        }

        Ok(budget.unsolvable(stats))
    }
}
