//! Breadth-first search ([`Bfs`]) over complete states.

use std::collections::VecDeque;

use rustc_hash::FxHashSet;

use crate::error::MiniplanError;
use crate::search::outcome::{Budget, Trail};
use crate::search::successors::SuccessorIndex;
use crate::search::{Planner, SearchLimits, SearchOutcome, SearchStats, Task};

/// Breadth-first search planner.
///
/// Explores the state space level by level, guaranteeing the shortest
/// (fewest-step) plan. Does not support action costs.
///
/// # Examples
///
/// ```
/// use miniplan::search::{Bfs, Planner};
///
/// let planner = Bfs::new();
/// assert_eq!(planner.name(), "bfs");
/// ```
#[derive(Default)]
pub struct Bfs {}

impl Bfs {
    /// Create a new BFS planner.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Planner for Bfs {
    fn name(&self) -> &'static str {
        "bfs"
    }

    fn describe(&self) -> &'static str {
        "Breadth-first search planner"
    }

    /// Runs breadth-first search on `task`. Never fails.
    fn solve(
        &mut self,
        task: &Task,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let budget = Budget::start(limits);
        let index = SuccessorIndex::new(task);
        let mut stats = SearchStats::default();
        let mut queue = VecDeque::new();
        let mut closed = FxHashSet::default();
        let mut trail = Trail::default();

        queue.push_back((task.init.clone(), Trail::ROOT));
        closed.insert(task.init.clone());

        while let Some((state, node)) = queue.pop_front() {
            stats.nodes_expanded += 1;
            if state.satisfies(&task.goal_pos, &task.goal_neg) {
                return Ok(budget.plan(trail.plan(node, task), stats));
            }

            if budget.exhausted(&stats) {
                return Ok(budget.limit_reached(stats));
            }

            for op in index.applicable(&state) {
                let next = task.successor(&state, op);
                if closed.insert(next.clone()) {
                    stats.nodes_generated += 1;
                    queue.push_back((next, trail.record(node, op.id)));
                }
            }
        }

        Ok(budget.unsolvable(stats))
    }
}
