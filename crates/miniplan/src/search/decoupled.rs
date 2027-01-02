//! Decoupled search ([`Decoupled`]): A* that handles independent parts of a task separately.

use decoupled_search::{Config, Factoring, LmCutHeuristic, Outcome};

use crate::error::MiniplanError;
use crate::finite_domain::reject_numeric;
use crate::finite_domain::{Changing, Encoding};
use crate::search::outcome::{Budget, Cancel, plan_from_ops};
use crate::search::{Planner, SearchLimits, SearchOutcome, SearchStats};
use crate::task::{OpId, Task};

/// Decoupled A* with the landmark-cut heuristic.
///
/// Splits the variables of a task into a center and leaves that only interact through it,
/// such as trucks and the packages they carry. A search state fixes the center and keeps, for
/// each leaf, the price of everything the leaf can reach. This avoids enumerating the
/// combinations of leaf states. Plans are optimal for any action costs.
///
/// If a task has no useful split, this is A* with the landmark-cut heuristic.
///
/// # Limits
///
/// The budgets are checked throughout the search. Setting up the heuristic is not
/// interrupted. [`SearchStats`] counts decoupled states, each of which stands for many states
/// of the task, so a plan can have more steps than the search generated states.
///
/// # Examples
///
/// ```
/// use miniplan::search::{Decoupled, Planner};
///
/// assert_eq!(Decoupled.name(), "decoupled");
/// ```
pub struct Decoupled;

impl Planner for Decoupled {
    fn name(&self) -> &'static str {
        "decoupled"
    }

    fn describe(&self) -> &'static str {
        "Decoupled A* search with the LM-cut heuristic"
    }

    /// Runs the search on `task`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] if decoupled search rejects the task.
    fn solve(
        &mut self,
        task: &Task,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        Self::solve_until(task, limits, &Cancel::default())
    }
}

impl Decoupled {
    /// [`Planner::solve`] that ends early, as if a limit was reached, once `cancel` is `true`.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Planner::solve`].
    pub(super) fn solve_until(
        task: &Task,
        limits: &SearchLimits,
        cancel: &Cancel,
    ) -> Result<SearchOutcome, MiniplanError> {
        let budget = Budget::start_until(limits, cancel);
        let unstarted = SearchStats::default();
        reject_numeric(task)?;
        let Some(changing) = Changing::new(Encoding::with_mutex_groups(task)) else {
            return Ok(budget.unsolvable(unstarted));
        };

        let encoded = &changing.task;
        let Some(factoring) = Factoring::auto_until(encoded, || budget.exhausted(&unstarted))
        else {
            return Ok(budget.limit_reached(unstarted));
        };

        let heuristic = LmCutHeuristic::new(encoded);
        let outcome = Config::default()
            .astar_until(encoded, &factoring, &heuristic, |counters| {
                budget.exhausted(&stats(counters))
            })
            .map_err(|error| MiniplanError::Unsupported(format!("decoupled search: {error}")))?;

        Ok(report(&outcome, &changing.operator_ids, task, &budget))
    }
}

/// The counters of a decoupled search as [`SearchStats`].
fn stats(counters: &decoupled_search::Statistics) -> SearchStats {
    SearchStats {
        nodes_expanded: counters.expanded,
        nodes_generated: counters.generated,
        ..SearchStats::default()
    }
}

/// Turns `outcome` into an outcome for `task`, whose operators are `operator_ids` in the
/// searched task.
fn report(
    outcome: &Outcome,
    operator_ids: &[OpId],
    task: &Task,
    budget: &Budget<'_>,
) -> SearchOutcome {
    let stats = stats(&outcome.statistics);
    if outcome.stopped {
        return budget.limit_reached(stats);
    }

    let Some(plan) = &outcome.plan else {
        return budget.unsolvable(stats);
    };
    let ops: Vec<OpId> = plan.ops.iter().map(|&op| operator_ids[op]).collect();

    budget.plan(plan_from_ops(&ops, task), stats)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::random_task::random_task;
    use crate::search::test_support::{
        check_against_blind_search, check_limits, make_op, make_test_task,
    };

    /// A used-up budget of any kind ends the search without an answer.
    #[test]
    fn stops_at_every_limit() {
        check_limits(&mut Decoupled);
    }

    /// Leaves are searched apart from each other: the search generates fewer states than
    /// their combinations.
    #[test]
    fn searches_leaves_separately() {
        let leaves = 4;
        let (off, on) = (2 * leaves, 2 * leaves + 1);
        let mut ops = vec![make_op(0, "switch", &[off], &[], &[on], &[off], 1)];
        ops.extend((0..leaves).map(|leaf| {
            let (from, to) = (2 * leaf, 2 * leaf + 1);
            make_op(leaf + 1, "deliver", &[on, from], &[], &[to], &[from], 1)
        }));
        let init: Vec<usize> = (0..=leaves).map(|leaf| 2 * leaf).collect();
        let goal: Vec<usize> = (0..leaves).map(|leaf| 2 * leaf + 1).collect();
        let task = make_test_task(2 * leaves + 2, &init, &goal, &[], ops);

        let outcome = Decoupled
            .solve(&task, &SearchLimits::default())
            .expect("supported");
        let SearchOutcome::Plan(plan, stats) = outcome else {
            panic!("no plan: {outcome:?}");
        };
        assert_eq!(plan.len(), leaves + 1);
        assert!(stats.nodes_generated < 5, "{stats:?}");
    }

    proptest! {
        /// Finds a plan of the same cost as blind A*, or agrees that there is none.
        #[test]
        fn agrees_with_blind_search(task in random_task()) {
            check_against_blind_search(&mut Decoupled, &task);
        }
    }
}
