//! A* search ([`Astar`]) over complete states with a pluggable [`Heuristic`].

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use rustc_hash::FxHashMap;

use crate::error::MiniplanError;
use crate::search::outcome::{Budget, Cancel, Trail};
use crate::search::successors::SuccessorIndex;
use crate::search::{HValue, Planner, SearchLimits, SearchOutcome, SearchStats};
use crate::search::{Heuristic, PreparedHeuristic};
use crate::task::{State, Task};

/// An open A* node. Ordered by [`AstarNode::f_score`] only, smallest first.
#[derive(Debug, Clone)]
struct AstarNode {
    /// `g + h`: path cost so far plus the heuristic estimate to the goal.
    f_score: HValue,
    /// Cost of the path that opened this node. A cheaper path to [`AstarNode::state`] may
    /// have been found since; the node is then skipped.
    g_score: f64,
    /// The state this node stands for.
    state: State,
    /// The number of this node in the search's [`Trail`].
    node: usize,
}

impl PartialEq for AstarNode {
    fn eq(&self, other: &Self) -> bool {
        self.f_score == other.f_score
    }
}

impl Eq for AstarNode {}

impl PartialOrd for AstarNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AstarNode {
    fn cmp(&self, other: &Self) -> Ordering {
        // Reverse for min-heap
        other
            .f_score
            .0
            .partial_cmp(&self.f_score.0)
            .unwrap_or(Ordering::Equal)
    }
}

/// A* search with a pluggable heuristic.
///
/// A* expands nodes in order of `f = g + h`, where `g` is the cost from the
/// start and `h` is the heuristic estimate to the goal. With an admissible
/// heuristic, A* guarantees optimal solutions. A state reached again more cheaply is
/// expanded again, so the heuristic need not be consistent.
///
/// # Examples
///
/// ```
/// use miniplan::search::{Astar, Planner};
/// use miniplan::heuristic::HFF;
///
/// let planner = Astar::new(Box::new(HFF));
/// assert_eq!(planner.name(), "astar");
/// ```
pub struct Astar {
    /// Estimates the cost from a state to the goal; the `h` in `f = g + h`.
    heuristic: Box<dyn Heuristic>,
}

impl Astar {
    /// Create a new A* planner with the given heuristic.
    #[must_use]
    pub fn new(heuristic: Box<dyn Heuristic>) -> Self {
        Astar { heuristic }
    }

    /// The successors of `node` that were not reached as cheaply before,
    /// recording their new `g` in `g_scores` and their links in `trail`. `estimate`
    /// and `index` belong to the task. States the heuristic calls dead ends are dropped.
    fn successors(
        estimate: &PreparedHeuristic<'_>,
        index: &SuccessorIndex<'_>,
        node: &AstarNode,
        g_scores: &mut FxHashMap<State, f64>,
        trail: &mut Trail,
    ) -> Vec<AstarNode> {
        let mut successors = Vec::new();
        for op in index.applicable(&node.state) {
            let next = index.task.successor(&node.state, op);
            let new_g = node.g_score + f64::from(op.cost);
            if g_scores
                .get(&next)
                .is_some_and(|&existing_g| new_g >= existing_g)
            {
                continue;
            }

            g_scores.insert(next.clone(), new_g);
            let h = estimate(&next);
            if h == HValue::INFINITY {
                continue;
            }

            successors.push(AstarNode {
                f_score: HValue(new_g + h.0),
                g_score: new_g,
                state: next,
                node: trail.record(node.node, op.id),
            });
        }

        successors
    }
}

impl Planner for Astar {
    fn name(&self) -> &'static str {
        "astar"
    }

    fn describe(&self) -> &'static str {
        "A* search with pluggable heuristic"
    }

    /// Runs A* on `task`. Never fails.
    fn solve(
        &mut self,
        task: &Task,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        Ok(self.solve_until(task, limits, &Cancel::default()))
    }
}

impl Astar {
    /// [`Planner::solve`] that ends early, as if a limit was reached, once `cancel` is `true`.
    pub(super) fn solve_until(
        &self,
        task: &Task,
        limits: &SearchLimits,
        cancel: &Cancel,
    ) -> SearchOutcome {
        let budget = Budget::start_until(limits, cancel);
        let index = SuccessorIndex::new(task);
        let estimate = self.heuristic.prepare(task);
        let mut stats = SearchStats::default();
        let mut open = BinaryHeap::new();
        let mut g_scores = FxHashMap::default();
        let mut trail = Trail::default();

        let init_h = estimate(&task.init);
        if init_h == HValue::INFINITY {
            return budget.unsolvable(stats);
        }

        open.push(AstarNode {
            f_score: init_h,
            g_score: 0.0,
            state: task.init.clone(),
            node: Trail::ROOT,
        });
        g_scores.insert(task.init.clone(), 0.0);

        while let Some(node) = open.pop() {
            if node.g_score > g_scores[&node.state] {
                continue;
            }

            stats.nodes_expanded += 1;
            if node.state.satisfies(&task.goal_pos, &task.goal_neg) {
                return budget.plan(trail.plan(node.node, task), stats);
            }

            if budget.exhausted(&stats) {
                return budget.limit_reached(stats);
            }

            for successor in Self::successors(&estimate, &index, &node, &mut g_scores, &mut trail) {
                stats.nodes_generated += 1;
                open.push(successor);
            }
        }

        budget.unsolvable(stats)
    }
}
