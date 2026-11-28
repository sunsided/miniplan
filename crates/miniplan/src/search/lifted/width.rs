//! Lifted width-based planners: IW, SIW and BFWS from the [`width_search`] crate over a
//! [`LiftedTask`], with the fluent atoms as novelty features.

use std::cell::Cell;

use width_search::{GoalCount, RelaxedPlan, SearchResult, WidthProblem};

use super::plan_from_actions;
use crate::error::MiniplanError;
use crate::lifted::{Aggregate, Exploration, LiftedAction, LiftedState, LiftedTask, ObjectId};
use crate::search::outcome::Budget;
use crate::search::{LiftedPlanner, PlannerCapabilities, SearchLimits, SearchOutcome, SearchStats};

/// Largest novelty table for width 2, in bytes. Larger tables are refused instead of
/// allocated.
const MAX_PAIR_TABLE_BYTES: u64 = 256 * 1024 * 1024;

/// The width-based algorithm of a [`LiftedWidth`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WidthAlgorithm {
    /// IW(k): breadth-first search that prunes states of novelty above `k`. Incomplete.
    Iw,
    /// Serialized IW: IW runs towards one more goal atom each, up to width `k`. Incomplete.
    Siw,
    /// BFWS(f5): best-first by novelty, goal count and relaxed-plan progress. Complete.
    Bfws,
}

/// A lifted width-based planner.
///
/// # Examples
///
/// ```
/// use miniplan::search::{LiftedPlanner, LiftedWidth, WidthAlgorithm};
///
/// let planner = LiftedWidth::new(WidthAlgorithm::Bfws, 2);
/// assert_eq!(planner.name(), "lifted-bfws");
/// ```
#[derive(Debug, Clone)]
pub struct LiftedWidth {
    /// Which algorithm to run.
    algorithm: WidthAlgorithm,
    /// The novelty width `k` (for SIW the largest width tried). 1 or 2.
    width: usize,
}

impl LiftedWidth {
    /// A width-based planner running `algorithm` with novelty width `width`.
    ///
    /// # Panics
    ///
    /// Panics if `width` is 0.
    #[must_use]
    pub fn new(algorithm: WidthAlgorithm, width: usize) -> Self {
        assert!(width > 0, "novelty width must be positive");

        Self { algorithm, width }
    }
}

impl WidthAlgorithm {
    /// The registry name of the planner running this algorithm.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Iw => "lifted-iw",
            Self::Siw => "lifted-siw",
            Self::Bfws => "lifted-bfws",
        }
    }

    /// A short description of the planner running this algorithm.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Iw => "Lifted iterated width IW(k) (incomplete, no grounding)",
            Self::Siw => "Lifted serialized IW (incomplete, no grounding)",
            Self::Bfws => "Lifted best-first width search BFWS(f5) (no grounding)",
        }
    }

    /// The capabilities of the planner running this algorithm.
    #[must_use]
    pub fn capabilities(self) -> PlannerCapabilities {
        PlannerCapabilities::CLASSICAL | PlannerCapabilities::NEGATIVE_PRECONDS
    }
}

impl LiftedPlanner for LiftedWidth {
    fn name(&self) -> &'static str {
        self.algorithm.name()
    }

    fn describe(&self) -> &'static str {
        self.algorithm.describe()
    }

    fn capabilities(&self) -> PlannerCapabilities {
        self.algorithm.capabilities()
    }

    /// Runs the width-based search.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] when the task has more possible fluent atoms
    /// than `u32` feature ids can number, or when the width-2 novelty table would exceed
    /// 256 MiB.
    fn solve(
        &mut self,
        task: &LiftedTask,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let budget = Budget::start(limits);
        let problem = Problem::new(task, &budget)?;
        check_novelty_table(problem.num_features, self.width)?;

        let result = match self.algorithm {
            WidthAlgorithm::Iw => width_search::iw(&problem, self.width),
            WidthAlgorithm::Siw => width_search::siw(&problem, self.width),
            WidthAlgorithm::Bfws => width_search::bfws_r(&problem, self.width),
        };

        Ok(self.outcome(task, result, problem.over_budget.get(), &budget))
    }
}

impl LiftedWidth {
    /// Maps a width-search result onto a [`SearchOutcome`].
    ///
    /// Without a plan: a tripped budget is a limit, BFWS proves unsolvability, and IW and
    /// SIW, being incomplete, only report that they found nothing.
    fn outcome(
        &self,
        task: &LiftedTask,
        result: SearchResult<LiftedAction>,
        over_budget: bool,
        budget: &Budget<'_>,
    ) -> SearchOutcome {
        let stats = SearchStats {
            nodes_expanded: result.expanded as u64,
            nodes_generated: result.generated as u64,
            ..SearchStats::default()
        };

        match result.plan {
            Some(actions) => budget.plan(plan_from_actions(task, &actions), stats),
            None if over_budget => budget.limit_reached(stats),
            None if self.algorithm == WidthAlgorithm::Bfws => budget.unsolvable(stats),
            None => budget.no_plan_found(stats),
        }
    }
}

/// Refuses a width-2 novelty table over [`MAX_PAIR_TABLE_BYTES`].
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] naming the feature count.
fn check_novelty_table(num_features: usize, width: usize) -> Result<(), MiniplanError> {
    if width < 2 {
        return Ok(());
    }

    let n = num_features as u64;
    let pair_bytes = n.saturating_mul(n.saturating_sub(1)) / 2 / 8;
    if pair_bytes > MAX_PAIR_TABLE_BYTES {
        return Err(MiniplanError::Unsupported(format!(
            "width-{width} novelty table over {num_features} atom features needs \
             {pair_bytes} bytes; use width 1"
        )));
    }

    Ok(())
}

/// A [`LiftedTask`] as a [`width_search`] problem.
///
/// Features number every possible fluent atom: `offset[p] + Σ args[i] · n^i` over `n`
/// objects. All objects count for every argument, since nothing guarantees that an atom's
/// arguments lie in its predicate's declared types.
struct Problem<'t, 'b> {
    /// The task searched.
    task: &'t LiftedTask,
    /// The caller's limits, checked on every expansion.
    budget: &'b Budget<'b>,
    /// First feature id of each predicate; unused for static predicates.
    offsets: Vec<u32>,
    /// Total number of features.
    num_features: usize,
    /// Expansions so far.
    expansions: Cell<u64>,
    /// Whether the budget ran out.
    ///
    /// shortcut: width-search takes no budget, so once this is set the adapter reports no
    /// successors and the search drains; replace once width-search accepts a budget.
    over_budget: Cell<bool>,
}

impl<'t, 'b> Problem<'t, 'b> {
    /// Numbers the fluent atoms of `task`.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::Unsupported`] if there are more than `u32::MAX` of them.
    fn new(task: &'t LiftedTask, budget: &'b Budget<'b>) -> Result<Self, MiniplanError> {
        let n = task.objects.len() as u64;
        let mut offsets = Vec::with_capacity(task.predicates.len());
        let mut next: u64 = 0;

        for predicate in &task.predicates {
            offsets.push(u32::try_from(next).map_err(|_| too_many_features())?);
            if predicate.fluent {
                let count = u32::try_from(predicate.arity)
                    .ok()
                    .and_then(|arity| n.checked_pow(arity))
                    .ok_or_else(too_many_features)?;
                next = next.checked_add(count).ok_or_else(too_many_features)?;
            }
        }

        let num_features = u32::try_from(next).map_err(|_| too_many_features())?;

        Ok(Self {
            task,
            budget,
            offsets,
            num_features: num_features as usize,
            expansions: Cell::new(0),
            over_budget: Cell::new(false),
        })
    }

    /// The feature id of the fluent atom `predicate(args)`.
    fn feature(&self, predicate: usize, args: &[ObjectId]) -> u32 {
        let n = u32::try_from(self.task.objects.len()).expect("object ids fit u32");
        let index = args.iter().rev().fold(0u32, |acc, &arg| acc * n + arg);

        self.offsets[predicate] + index
    }

    /// Counts one expansion and returns whether the budget is used up.
    fn exhausted(&self) -> bool {
        let expansions = self.expansions.get() + 1;
        self.expansions.set(expansions);

        let stats = SearchStats {
            nodes_expanded: expansions,
            ..SearchStats::default()
        };
        if self.budget.exhausted(&stats) {
            self.over_budget.set(true);
        }

        self.over_budget.get()
    }
}

/// The error for a task with more fluent atoms than `u32` feature ids.
fn too_many_features() -> MiniplanError {
    MiniplanError::Unsupported("more possible fluent atoms than u32 feature ids".into())
}

impl WidthProblem for Problem<'_, '_> {
    type State = LiftedState;
    type Action = LiftedAction;

    fn initial_state(&self) -> LiftedState {
        self.task.init.clone()
    }

    fn successors(&self, state: &LiftedState, out: &mut Vec<(LiftedAction, LiftedState)>) {
        if self.exhausted() {
            return;
        }

        self.task.for_each_applicable(state, |action, _| {
            let next = self.task.apply(state, &action);
            out.push((action, next));
        });
    }

    fn features(&self, state: &LiftedState, out: &mut Vec<u32>) {
        out.extend(state.atoms().map(|(p, args)| self.feature(p, args)));
    }

    fn num_features(&self) -> usize {
        self.num_features
    }

    fn is_goal(&self, state: &LiftedState) -> bool {
        self.task.is_goal(state)
    }
}

impl GoalCount for Problem<'_, '_> {
    fn unsatisfied_goals(&self, state: &LiftedState) -> usize {
        self.task.unsatisfied_goals(state)
    }
}

impl RelaxedPlan for Problem<'_, '_> {
    fn relaxed_plan_features(&self, state: &LiftedState, out: &mut Vec<u32>) {
        let exploration = Exploration::run(self.task, state, Aggregate::Sum);
        let Some(plan) = exploration.relaxed_plan() else {
            return;
        };

        let mut atom = Vec::new();
        for action in &plan {
            for pattern in &self.task.schemas[action.schema].add {
                crate::lifted::instantiate(pattern, &action.args, &mut atom);
                out.push(self.feature(pattern.predicate, &atom));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The width-2 table is refused once it would exceed the cap, and width 1 never is.
    #[test]
    fn novelty_table_cap() {
        assert!(check_novelty_table(1_000, 2).is_ok());
        assert!(check_novelty_table(100_000, 2).is_err());
        assert!(check_novelty_table(100_000_000, 1).is_ok());
    }
}
