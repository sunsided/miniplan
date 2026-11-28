//! Lifted planners: breadth-first, greedy best-first and A* search over a [`LiftedTask`],
//! run by the [`heuristic_search`] crate, and width-based search (see [`width`]).

mod width;

use heuristic_search::{Outcome, Solution, Stats, Successors};

use crate::error::MiniplanError;
use crate::lifted::{Aggregate, Exploration, LiftedAction, LiftedState, LiftedTask};
use crate::plan::{Plan, PlanStep};
use crate::search::outcome::Budget;
use crate::search::{
    LiftedPlanner, PlannerCapabilities, PlannerConfig, RegisteredLiftedPlanner, SearchLimits,
    SearchOutcome, SearchStats,
};

pub use width::{LiftedWidth, WidthAlgorithm};

/// The state estimate a lifted planner searches with, named like the grounded heuristics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LiftedHeuristic {
    /// Number of unsatisfied goal literals, positive and negative.
    GoalCount,
    /// 0 in goal states, 1 elsewhere.
    Blind,
    /// Always 0.
    Zero,
    /// h^add over the lifted delete relaxation.
    HAdd,
    /// h^max over the lifted delete relaxation; admissible.
    HMax,
    /// Cost of a relaxed plan extracted from the h^add exploration (h^FF).
    #[default]
    HFF,
}

impl LiftedHeuristic {
    /// The heuristic named by the `heuristic` option: one of the built-in heuristic names.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::InvalidHeuristic`] for any other name.
    ///
    /// # Examples
    ///
    /// ```
    /// use miniplan::search::LiftedHeuristic;
    ///
    /// assert_eq!(LiftedHeuristic::from_name("hmax").unwrap(), LiftedHeuristic::HMax);
    /// assert!(LiftedHeuristic::from_name("lm-cut").is_err());
    /// ```
    pub fn from_name(name: &str) -> Result<Self, MiniplanError> {
        match name {
            "goal-count" => Ok(Self::GoalCount),
            "blind" => Ok(Self::Blind),
            "zero" => Ok(Self::Zero),
            "hadd" => Ok(Self::HAdd),
            "hmax" => Ok(Self::HMax),
            "hff" => Ok(Self::HFF),
            _ => Err(MiniplanError::InvalidHeuristic(name.to_owned())),
        }
    }

    /// Estimates the cost from `state` to the goal of `task`.
    ///
    /// `None` when the relaxed heuristics prove the goal unreachable: the relaxation ignores
    /// deletes and negative preconditions, so such a state is a real dead end.
    #[must_use]
    pub fn estimate(self, task: &LiftedTask, state: &LiftedState) -> Option<u32> {
        let estimate = match self {
            Self::GoalCount => u64::try_from(task.unsatisfied_goals(state)).unwrap_or(u64::MAX),
            Self::Blind => u64::from(!task.is_goal(state)),
            Self::Zero => 0,
            Self::HAdd => {
                Exploration::run(task, state, Aggregate::Sum).goal_cost(Aggregate::Sum)?
            }
            Self::HMax => {
                Exploration::run(task, state, Aggregate::Max).goal_cost(Aggregate::Max)?
            }
            Self::HFF => Exploration::run(task, state, Aggregate::Sum)
                .relaxed_plan()?
                .iter()
                .map(|action| u64::from(task.schemas[action.schema].cost))
                .sum(),
        };

        Some(u32::try_from(estimate).unwrap_or(u32::MAX))
    }
}

/// The search algorithm of a [`LiftedSearch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiftedAlgorithm {
    /// Breadth-first search: fewest steps, no heuristic.
    Bfs,
    /// Greedy best-first search by the heuristic.
    Gbfs,
    /// A* search: cheapest plan with an admissible heuristic (`hmax`, `zero`, `blind`).
    Astar,
}

/// A lifted planner that runs one [`heuristic_search`] algorithm over a [`LiftedTask`].
///
/// # Examples
///
/// ```
/// use miniplan::search::{LiftedAlgorithm, LiftedHeuristic, LiftedPlanner, LiftedSearch};
///
/// let planner = LiftedSearch::new(LiftedAlgorithm::Gbfs, LiftedHeuristic::HFF);
/// assert_eq!(planner.name(), "lifted-gbfs");
/// ```
#[derive(Debug, Clone)]
pub struct LiftedSearch {
    /// Which algorithm to run.
    algorithm: LiftedAlgorithm,
    /// The heuristic of GBFS and A*; ignored by BFS.
    heuristic: LiftedHeuristic,
}

impl LiftedSearch {
    /// A lifted planner running `algorithm` with `heuristic`.
    #[must_use]
    pub fn new(algorithm: LiftedAlgorithm, heuristic: LiftedHeuristic) -> Self {
        Self {
            algorithm,
            heuristic,
        }
    }
}

impl LiftedAlgorithm {
    /// The registry name of the planner running this algorithm.
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Bfs => "lifted-bfs",
            Self::Gbfs => "lifted-gbfs",
            Self::Astar => "lifted-astar",
        }
    }

    /// A short description of the planner running this algorithm.
    #[must_use]
    pub fn describe(self) -> &'static str {
        match self {
            Self::Bfs => "Lifted breadth-first search (no grounding)",
            Self::Gbfs => "Lifted greedy best-first search (no grounding)",
            Self::Astar => "Lifted A* search (no grounding)",
        }
    }

    /// The capabilities of the planner running this algorithm.
    #[must_use]
    pub fn capabilities(self) -> PlannerCapabilities {
        let base = PlannerCapabilities::CLASSICAL | PlannerCapabilities::NEGATIVE_PRECONDS;
        match self {
            Self::Bfs | Self::Gbfs => base,
            Self::Astar => base | PlannerCapabilities::ACTION_COSTS,
        }
    }
}

impl LiftedPlanner for LiftedSearch {
    fn name(&self) -> &'static str {
        self.algorithm.name()
    }

    fn describe(&self) -> &'static str {
        self.algorithm.describe()
    }

    fn capabilities(&self) -> PlannerCapabilities {
        self.algorithm.capabilities()
    }

    /// Runs the search. Never fails.
    fn solve(
        &mut self,
        task: &LiftedTask,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let budget = Budget::start(limits);
        let graph = Graph(task);
        let goal = |state: &LiftedState| task.is_goal(state);
        let heuristic = heuristic_search::heuristic_fn(|state: &LiftedState| {
            self.heuristic.estimate(task, state)
        });
        let stop = |stats: &Stats| budget.exhausted(&search_stats(stats));
        let start = task.init.clone();

        let result = match self.algorithm {
            LiftedAlgorithm::Bfs => heuristic_search::bfs(&graph, start, &goal, stop),
            LiftedAlgorithm::Gbfs => heuristic_search::gbfs(&graph, start, &goal, heuristic, stop),
            LiftedAlgorithm::Astar => {
                heuristic_search::a_star(&graph, start, &goal, heuristic, stop)
            }
        };

        let stats = search_stats(&result.stats);
        Ok(match result.outcome {
            Outcome::Found(solution) => budget.plan(lifted_plan(task, &solution), stats),
            Outcome::Unsolvable => budget.unsolvable(stats),
            Outcome::LimitReached => budget.limit_reached(stats),
            Outcome::Cutoff => budget.no_plan_found(stats),
        })
    }
}

/// The state space of a [`LiftedTask`], as a graph for [`heuristic_search`].
struct Graph<'t>(&'t LiftedTask);

impl Successors for Graph<'_> {
    type State = LiftedState;
    type Action = LiftedAction;
    type Cost = u32;

    fn successors(
        &self,
        state: &LiftedState,
        mut emit: impl FnMut(LiftedAction, LiftedState, u32),
    ) {
        self.0.for_each_applicable(state, |action, cost| {
            let next = self.0.apply(state, &action);
            emit(action, next, cost);
        });
    }
}

/// The node counts of `stats` as [`SearchStats`].
fn search_stats(stats: &Stats) -> SearchStats {
    SearchStats {
        nodes_expanded: stats.expanded,
        nodes_generated: stats.generated,
        ..SearchStats::default()
    }
}

/// The plan of a found `solution`: the actions by name, with their summed cost.
fn lifted_plan(task: &LiftedTask, solution: &Solution<LiftedState, LiftedAction, u32>) -> Plan {
    plan_from_actions(task, &solution.actions)
}

/// The plan that applies `actions` in order, summing their costs.
pub(super) fn plan_from_actions(task: &LiftedTask, actions: &[LiftedAction]) -> Plan {
    let mut plan = Plan::new();
    for action in actions {
        plan.steps.push(PlanStep {
            op_id: None,
            op_name: task.action_name(action),
        });
        plan.cost += f64::from(task.schemas[action.schema].cost);
    }

    plan
}

/// The built-in lifted planners, for [`Registry::with_builtins`](crate::search::Registry).
///
/// `lifted-gbfs` and `lifted-astar` take the `heuristic` option (default `hff`); the width
/// planners take `width` (1 or 2; default 1 for `lifted-iw`, 2 otherwise).
pub(super) fn builtin_lifted_planners() -> Vec<RegisteredLiftedPlanner> {
    let search = |algorithm: LiftedAlgorithm| RegisteredLiftedPlanner {
        name: algorithm.name(),
        description: algorithm.describe(),
        capabilities: algorithm.capabilities(),
        factory: std::sync::Arc::new(move |cfg| {
            Ok(Box::new(LiftedSearch::new(
                algorithm,
                heuristic_option(cfg)?,
            )))
        }),
    };
    let width = |algorithm: WidthAlgorithm, default: usize| RegisteredLiftedPlanner {
        name: algorithm.name(),
        description: algorithm.describe(),
        capabilities: algorithm.capabilities(),
        factory: std::sync::Arc::new(move |cfg| {
            Ok(Box::new(LiftedWidth::new(
                algorithm,
                width_option(cfg, default)?,
            )))
        }),
    };

    vec![
        search(LiftedAlgorithm::Bfs),
        search(LiftedAlgorithm::Gbfs),
        search(LiftedAlgorithm::Astar),
        width(WidthAlgorithm::Iw, 1),
        width(WidthAlgorithm::Siw, 2),
        width(WidthAlgorithm::Bfws, 2),
    ]
}

/// The heuristic named by the `heuristic` option of `cfg`; [`LiftedHeuristic::HFF`]
/// without it.
///
/// # Errors
///
/// Returns [`MiniplanError::InvalidHeuristic`] for an unknown name.
fn heuristic_option(cfg: &PlannerConfig) -> Result<LiftedHeuristic, MiniplanError> {
    cfg.opts
        .get("heuristic")
        .map_or(Ok(LiftedHeuristic::default()), |name| {
            LiftedHeuristic::from_name(name)
        })
}

/// The novelty width of the `width` option of `cfg`, `default` without it.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] for anything but `1` or `2`.
fn width_option(cfg: &PlannerConfig, default: usize) -> Result<usize, MiniplanError> {
    match cfg.opts.get("width").map(String::as_str) {
        None => Ok(default),
        Some("1") => Ok(1),
        Some("2") => Ok(2),
        Some(other) => Err(MiniplanError::Unsupported(format!(
            "novelty width `{other}` (expected 1 or 2)"
        ))),
    }
}
