//! Symbolic search ([`Symbolic`]): bidirectional uniform-cost search on decision diagrams.

use std::time::Instant;

use sas_plus::Task as SasTask;
use symbolic_search::{Config, Error, Solution, SymbaConfig, SymbolicTask};

use crate::error::MiniplanError;
use crate::finite_domain::{Changing, Encoding};
use crate::search::outcome::{Budget, plan_from_ops};
use crate::search::{Planner, SearchLimits, SearchOutcome, SearchStats};
use crate::task::{OpId, Task};

/// Bytes of memory per node of the decision diagrams: the node, its slot in the node table
/// and its share of the operation cache.
const NODE_BYTES: u64 = 64;

/// Operators of equal cost are merged into diagrams of up to this many nodes. More merging
/// makes expansions faster, but building the diagrams much slower.
const MERGED_NODES: usize = 1000;

/// How much the node table grows when it is full.
const GROWTH: usize = 4;

/// Symbolic bidirectional uniform-cost search.
///
/// Expands whole sets of states at once, stored as binary decision diagrams (BDDs). This
/// makes it strong where a task has very many states with a regular structure. It needs no
/// heuristic, and plans are optimal for any action costs.
///
/// # Limits
///
/// The time budget covers all the work, but it is only checked between expansions. Building
/// the diagrams of a large task and expanding a large set cannot be interrupted, so the
/// planner can overrun the budget by far. [`SearchLimits::node_budget`] counts
/// expansions of sets, and [`SearchLimits::memory_mb`] limits the size of the decision
/// diagrams. [`SearchStats::nodes_expanded`] stays 0.
///
/// # Examples
///
/// ```
/// use miniplan::search::{Planner, Symbolic};
///
/// assert_eq!(Symbolic.name(), "symbolic");
/// ```
pub struct Symbolic;

impl Planner for Symbolic {
    fn name(&self) -> &'static str {
        "symbolic"
    }

    fn describe(&self) -> &'static str {
        "Symbolic bidirectional uniform-cost search (BDDs)"
    }

    /// Runs the search on `task`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] if the task needs too many variables.
    fn solve(
        &mut self,
        task: &Task,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let start = Instant::now();
        let budget = Budget::start(limits);
        let stats = SearchStats::default();
        let Some(changing) = Changing::new(Encoding::with_mutex_groups(task)) else {
            return Ok(budget.unsolvable(stats));
        };

        match search(&changing.task, limits, start) {
            Ok(Some(solution)) => {
                let ops = solution.plan.iter().map(|&op| changing.operator_ids[op]);
                let ops: Vec<OpId> = ops.collect();
                Ok(budget.plan(plan_from_ops(&ops, task), stats))
            }
            Ok(None) => Ok(budget.unsolvable(stats)),
            Err(Error::BudgetExhausted { .. } | Error::OutOfMemory) => {
                Ok(budget.limit_reached(stats))
            }
            Err(error) => {
                let message = format!("symbolic search: {error}");
                Err(MiniplanError::Unsupported(message))
            }
        }
    }
}

/// Searches with growing node tables until one is large enough. The time budget runs from
/// `start`.
///
/// # Errors
///
/// Returns [`Error::OutOfMemory`] if the largest table within `limits` is too small,
/// [`Error::BudgetExhausted`] once the time or node budget is used up, and the errors of
/// [`SymbolicTask::new`].
fn search(
    task: &SasTask,
    limits: &SearchLimits,
    start: Instant,
) -> Result<Option<Solution>, Error> {
    let mut config = Config {
        merge_node_limit: MERGED_NODES,
        ..Config::for_task(task)
    };
    let largest = largest_table(limits).min(config.max_node_capacity);

    loop {
        config.node_capacity = config.node_capacity.min(largest);
        config.cache_capacity = config.node_capacity / 4;
        // The crate would retry by itself, but with the whole time budget each time.
        config.max_node_capacity = config.node_capacity;

        // Without these two limits, the search never turns to abstractions. They cost more
        // than they gain on the tasks of past competitions.
        let uniform_cost = SymbaConfig {
            frontier_node_limit: usize::MAX,
            abstract_node_limit: usize::MAX,
            max_expansions: limits.node_budget,
            time_limit: limits
                .time_budget
                .map(|time| time.saturating_sub(start.elapsed())),
            ..SymbaConfig::default()
        };
        let result =
            SymbolicTask::new(task, config).and_then(|symbolic| symbolic.symba_with(&uniform_cost));

        if result != Err(Error::OutOfMemory) || config.node_capacity == largest {
            return result;
        }

        config.node_capacity = config.node_capacity.saturating_mul(GROWTH);
    }
}

/// The number of nodes that fit into the memory limit of `limits`.
fn largest_table(limits: &SearchLimits) -> usize {
    let Some(mib) = limits.memory_mb else {
        return usize::MAX;
    };
    let nodes = mib.saturating_mul(1024 * 1024) / NODE_BYTES;

    usize::try_from(nodes).unwrap_or(usize::MAX).max(1)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use proptest::prelude::*;

    use super::*;
    use crate::heuristic::HZero;
    use crate::random_task::random_task;
    use crate::search::Astar;
    use crate::search::test_support::{make_op, make_test_task};

    /// A used-up budget of any kind ends the search without an answer.
    #[test]
    fn stops_at_every_limit() {
        let ops = vec![
            make_op(0, "first", &[0], &[], &[1], &[0], 1),
            make_op(1, "second", &[1], &[], &[2], &[1], 1),
        ];
        let task = make_test_task(10, &[0], &[2], &[], ops);
        let none = SearchLimits::default();
        let limits = [
            SearchLimits {
                time_budget: Some(Duration::ZERO),
                ..none.clone()
            },
            SearchLimits {
                node_budget: Some(0),
                ..none.clone()
            },
            SearchLimits {
                memory_mb: Some(0),
                ..none.clone()
            },
        ];

        for limits in limits {
            let outcome = Symbolic.solve(&task, &limits).expect("supported");
            assert!(
                matches!(outcome, SearchOutcome::LimitReached(_)),
                "{limits:?}: {outcome:?}"
            );
        }

        let outcome = Symbolic.solve(&task, &none).expect("supported");
        assert!(matches!(outcome, SearchOutcome::Plan(plan, _) if plan.len() == 2));
    }

    proptest! {
        /// Finds a plan of the same cost as blind A*, or agrees that there is none. The tasks
        /// have conditional effects, negative conditions, free operators and constant facts.
        #[test]
        fn agrees_with_blind_search(task in random_task()) {
            let limits = SearchLimits::default();
            let blind = Astar::new(Box::new(HZero)).solve(&task, &limits).expect("supported");
            let symbolic = Symbolic.solve(&task, &limits).expect("supported");

            match (blind, symbolic) {
                (SearchOutcome::Unsolvable(_), SearchOutcome::Unsolvable(_)) => {}
                (SearchOutcome::Plan(cheapest, _), SearchOutcome::Plan(plan, _)) => {
                    prop_assert_eq!(cheapest.cost.to_bits(), plan.cost.to_bits());
                    let mut state = task.init.clone();
                    for step in &plan.steps {
                        let op = &task.operators[step.op_id.expect("grounded").0];
                        prop_assert!(state.applicable(op));
                        state = state.apply(op);
                    }
                    prop_assert!(state.satisfies(&task.goal_pos, &task.goal_neg));
                }
                (blind, symbolic) => prop_assert!(false, "{:?} but {:?}", blind, symbolic),
            }
        }
    }
}
