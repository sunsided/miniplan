//! Search budgets, plan assembly and the terminal outcomes every planner reports.
//!
//! Planners create one [`Budget`] when a search starts, ask it after each expansion whether
//! the [`SearchLimits`] are used up, and end through one of its outcome constructors, so
//! `elapsed`, `plan_cost` and `plan_length` in [`SearchStats`] are filled in the same way
//! everywhere.

use std::cell::Cell;
use std::hash::Hash;
use std::time::Instant;

use rustc_hash::FxHashMap;

use crate::error::MiniplanError;
use crate::plan::{Plan, PlanStep};
use crate::search::regression::Subgoal;
use crate::search::{SearchLimits, SearchOutcome, SearchStats};
use crate::task::{OpId, State, Task};

/// Parent links of a search tree: each node maps to its parent and the operator that led
/// from the parent to it.
///
/// The root maps to `(None, ROOT_OP)`. Every other node has `Some(parent)`.
pub(super) type ParentMap<T> = FxHashMap<T, (Option<T>, OpId)>;

/// Sentinel operator stored with the root of a [`ParentMap`]. Never a real operator index.
pub(super) const ROOT_OP: OpId = OpId(usize::MAX);

/// Expansions between two checks of the memory budget; see [`Budget::exhausted`].
const MEMORY_CHECK_INTERVAL: u64 = 256;

/// Bytes per mebibyte, the unit of [`SearchLimits::memory_mb`].
const MIB: u64 = 1024 * 1024;

/// Whether `bytes` of resident memory exceed a limit of `max_mib` mebibytes.
///
/// `bytes` is a `usize`, which is at most 64 bits wide on every supported target, so the
/// conversion cannot fail; the `u64::MAX` fallback only exists for wider `usize`s.
fn exceeds_mib(bytes: usize, max_mib: u64) -> bool {
    u64::try_from(bytes).unwrap_or(u64::MAX) > max_mib.saturating_mul(MIB)
}

/// The limits of one search run, together with the instant the run started.
pub(super) struct Budget<'l> {
    /// The caller's limits. `None` fields are unbounded.
    limits: &'l SearchLimits,
    /// When the search started; the reference point for the time budget and `elapsed`.
    start: Instant,
    /// The expansion count at or after which the memory budget is read next. A counter
    /// rather than a modulo, so a planner whose count jumps cannot skip the check.
    next_memory_check: Cell<u64>,
}

impl<'l> Budget<'l> {
    /// Starts the clock for a search bounded by `limits`.
    pub(super) fn start(limits: &'l SearchLimits) -> Self {
        Self {
            limits,
            start: Instant::now(),
            next_memory_check: Cell::new(0),
        }
    }

    /// Returns `true` once the node, time or memory budget is used up.
    ///
    /// The node budget is checked first and compares against
    /// [`SearchStats::nodes_expanded`] (`>=`), so a budget of `n` stops after the `n`-th
    /// expansion. The memory budget is checked on the first call and then once at least
    /// [`MEMORY_CHECK_INTERVAL`] more expansions have happened, since reading the process's
    /// memory costs a system call.
    pub(super) fn exhausted(&self, stats: &SearchStats) -> bool {
        let over_nodes = self
            .limits
            .node_budget
            .is_some_and(|max_nodes| stats.nodes_expanded >= max_nodes);

        over_nodes
            || self
                .limits
                .time_budget
                .is_some_and(|timeout| self.start.elapsed() >= timeout)
            || self.over_memory(stats)
    }

    /// Whether the process uses more resident memory than [`SearchLimits::memory_mb`], read
    /// only when the next check is due.
    ///
    /// Never `true` on platforms where the process's memory cannot be read.
    fn over_memory(&self, stats: &SearchStats) -> bool {
        let Some(max_mb) = self.limits.memory_mb else {
            return false;
        };

        if stats.nodes_expanded < self.next_memory_check.get() {
            return false;
        }

        self.next_memory_check
            .set(stats.nodes_expanded.saturating_add(MEMORY_CHECK_INTERVAL));

        memory_stats::memory_stats().is_some_and(|memory| exceeds_mib(memory.physical_mem, max_mb))
    }

    /// Ends the search with [`SearchOutcome::LimitReached`].
    pub(super) fn limit_reached(&self, stats: SearchStats) -> SearchOutcome {
        SearchOutcome::LimitReached(self.stamp(stats))
    }

    /// Ends the search with [`SearchOutcome::Unsolvable`].
    pub(super) fn unsolvable(&self, stats: SearchStats) -> SearchOutcome {
        SearchOutcome::Unsolvable(self.stamp(stats))
    }

    /// Ends the search with [`SearchOutcome::NoPlanFound`].
    pub(super) fn no_plan_found(&self, stats: SearchStats) -> SearchOutcome {
        SearchOutcome::NoPlanFound(self.stamp(stats))
    }

    /// Ends the search with `plan`, recording its cost and length in the stats.
    pub(super) fn plan(&self, plan: Plan, mut stats: SearchStats) -> SearchOutcome {
        stats.plan_cost = plan.cost;
        stats.plan_length = plan.len();

        SearchOutcome::Plan(plan, self.stamp(stats))
    }

    /// Records the time spent so far in `stats`.
    fn stamp(&self, mut stats: SearchStats) -> SearchStats {
        stats.elapsed = self.start.elapsed();
        stats
    }
}

/// Builds a [`Plan`] that applies `ops` in order, summing their costs.
///
/// Operator ids not present in `task` are skipped.
pub(super) fn plan_from_ops(ops: &[OpId], task: &Task) -> Plan {
    let mut plan = Plan::new();
    let mut total_cost = 0.0;
    for &op_id in ops {
        if let Some(op) = task.operators.get(op_id.0) {
            plan.steps.push(PlanStep {
                op_id: Some(op_id),
                op_name: op.name.clone(),
            });
            total_cost += f64::from(op.cost);
        }
    }

    plan.cost = total_cost;
    plan
}

/// How a forward search reached each of its nodes: one parent link per generated node.
///
/// Nodes are numbered in the order they are recorded. A link takes 16 bytes however deep
/// the node is, where a copy of the path would grow with the depth.
#[derive(Default)]
pub(super) struct Trail(Vec<(usize, OpId)>);

impl Trail {
    /// The number of the search root, which has no link.
    pub(super) const ROOT: usize = usize::MAX;

    /// Records a node reached from node `parent` through `op` and returns its number.
    pub(super) fn record(&mut self, parent: usize, op: OpId) -> usize {
        self.0.push((parent, op));

        self.0.len() - 1
    }

    /// The plan that leads from the root to `node`.
    pub(super) fn plan(&self, mut node: usize, task: &Task) -> Plan {
        let mut ops = Vec::new();
        while node != Self::ROOT {
            let (parent, op) = self.0[node];
            ops.push(op);
            node = parent;
        }

        ops.reverse();
        plan_from_ops(&ops, task)
    }
}

/// Collects the operators on the path from `node` up to the root of `parents`.
///
/// The result is ordered from `node` towards the root: reverse it for a forward search tree,
/// use it as is for a backward (regression) tree. A node missing from `parents` yields an
/// empty path.
///
/// # Panics
///
/// Panics if a non-root entry has no parent, which [`ParentMap`] rules out.
pub(super) fn ops_to_root<T: Clone + Eq + Hash>(parents: &ParentMap<T>, node: &T) -> Vec<OpId> {
    let mut ops = Vec::new();
    let mut current = node.clone();
    while let Some((parent, op)) = parents.get(&current) {
        if *op == ROOT_OP {
            break;
        }

        ops.push(*op);
        current = parent.clone().expect("only the root has no parent");
    }

    ops
}

/// Joins the forward path to `state` and the backward path from `subgoal` into one plan.
///
/// `state` must satisfy `subgoal`, so the forward operators followed by the backward ones
/// lead from the initial state to the goal.
pub(super) fn plan_through(
    forward_parents: &ParentMap<State>,
    state: &State,
    backward_parents: &ParentMap<Subgoal>,
    subgoal: &Subgoal,
    task: &Task,
) -> Plan {
    let mut ops = ops_to_root(forward_parents, state);
    ops.reverse();
    ops.extend(ops_to_root(backward_parents, subgoal));

    plan_from_ops(&ops, task)
}

/// Rejects tasks with conditional effects, which regression-based planners cannot handle.
///
/// # Errors
///
/// Returns [`MiniplanError::UnsupportedConditionalEffects`] if any operator of `task` has a
/// conditional effect.
pub(super) fn reject_conditional_effects(task: &Task) -> Result<(), MiniplanError> {
    if task.operators.iter().any(|op| !op.conditional.is_empty()) {
        return Err(MiniplanError::UnsupportedConditionalEffects);
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The limit is in MiB: 4 MiB of memory is within a 4 MiB limit, one byte more is over,
    /// and a KiB or GiB reading of the unit would land on the wrong side of these.
    #[test]
    fn memory_limit_is_in_mebibytes() {
        let four_mib = 4 * 1024 * 1024;

        assert!(!exceeds_mib(four_mib, 4));
        assert!(exceeds_mib(four_mib + 1, 4));
        assert!(!exceeds_mib(four_mib, 5));
        assert!(exceeds_mib(1, 0));
        assert!(!exceeds_mib(usize::MAX, u64::MAX));
    }
}
