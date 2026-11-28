//! Search algorithms for automated planning.
//!
//! This module provides a collection of search algorithms (planners) for solving
//! PDDL planning tasks. It includes unidirectional planners like BFS and A*,
//! bidirectional planners like `BiDij`, NBS, and BAE*, the plan-space
//! partial-order planner [`Pop`], and lifted planners ([`LiftedSearch`],
//! [`LiftedWidth`]) that search a [`LiftedTask`] without grounding it.
//!
//! # Entry points
//!
//! - [`Registry`] — a plugin-style registry of planners and heuristics.
//!   Use [`Registry::with_builtins`] to get all built-in algorithms.
//! - [`Solver`] — high-level solver that uses a [`Registry`] to build and run planners.
//!   [`Solver::solve_pddl`] grounds or lifts a parsed problem as the planner needs.
//!
//! # Using the registry
//!
//! ```
//! use miniplan::search::Registry;
//!
//! let registry = Registry::with_builtins();
//! let planners: Vec<&str> = registry.planners().map(|r| r.name).collect();
//! assert!(planners.contains(&"bfs"));
//! assert!(planners.contains(&"astar"));
//! ```
//!
//! # Planner traits
//!
//! The [`Planner`] trait defines the interface all planners implement.
//! Each planner reports its [`PlannerCapabilities`] and can solve a [`Task`].
//! within given [`SearchLimits`], returning a [`SearchOutcome`].

mod astar;
mod bae;
mod bfs;
mod bibfs_uc;
mod bidij;
mod gbfs;
mod lifted;
mod meet;
mod nbs;
mod open_list;
mod outcome;
mod pop;
mod regression;
#[cfg(test)]
mod test_support;

use std::time::Duration;

use bitflags::bitflags;

use crate::error::MiniplanError;
use crate::heuristic::{BlindHeuristic, GoalCountHeuristic, HAdd, HFF, HMax, HZero};
use crate::lifted::LiftedTask;
use crate::plan::Plan;
use crate::task::{State, Task};

pub use crate::task::OpId;
pub use astar::Astar;
pub use bae::Bae;
pub use bfs::Bfs;
pub use bibfs_uc::BibfsUc;
pub use bidij::BiDij;
pub use gbfs::Gbfs;
pub use lifted::{LiftedAlgorithm, LiftedHeuristic, LiftedSearch, LiftedWidth, WidthAlgorithm};
pub use nbs::Nbs;
pub use pop::{Pop, PopRanking};

/// A heuristic value returned by [`Heuristic::estimate`].
///
/// Wraps an `f64` and supports comparison, hashing, and an `INFINITY` constant.
///
/// # Examples
///
/// ```
/// use miniplan::search::HValue;
///
/// let h = HValue(3.5);
/// assert!(h.is_finite());
/// assert!(HValue::INFINITY.is_finite() == false);
/// ```
#[derive(Debug, Clone, Copy)]
pub struct HValue(pub f64);

impl HValue {
    /// An infinite heuristic value.
    pub const INFINITY: HValue = HValue(f64::INFINITY);

    /// Returns `true` if this value is finite (not infinity or NaN).
    #[must_use]
    pub fn is_finite(&self) -> bool {
        self.0.is_finite()
    }
}

impl PartialEq for HValue {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl PartialOrd for HValue {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        self.0.partial_cmp(&other.0)
    }
}

impl std::hash::Hash for HValue {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.0.to_bits().hash(state);
    }
}

bitflags! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    /// Capability flags describing what features a planner supports.
    ///
    /// Use bitwise operations to combine flags when checking if a planner
    /// can handle a given task.
    ///
    /// # Examples
    ///
    /// ```
    /// use miniplan::search::PlannerCapabilities;
    ///
    /// let caps = PlannerCapabilities::CLASSICAL | PlannerCapabilities::ACTION_COSTS;
    /// assert!(caps.contains(PlannerCapabilities::CLASSICAL));
    /// ```
    pub struct PlannerCapabilities: u32 {
        /// Classical STRIPS planning (positive preconditions, add/delete effects).
        const CLASSICAL           = 1 << 0;
        /// Negative preconditions (NOT predicates).
        const NEGATIVE_PRECONDS   = 1 << 1;
        /// Disjunctive preconditions or effects.
        const DISJUNCTIVE         = 1 << 2;
        /// Quantified preconditions (forall, exists).
        const QUANTIFIED_PRECONS  = 1 << 3;
        /// Conditional effects (when ... then ...).
        const CONDITIONAL_EFFECTS = 1 << 4;
        /// Action costs (non-uniform cost planning).
        const ACTION_COSTS        = 1 << 5;
        /// Guarantees optimal (minimum-cost) plans.
        const OPTIMAL             = 1 << 6;
    }
}

/// Limits that control search termination.
///
/// Any limit that is `None` is unbounded. When a limit is reached,
/// the planner returns [`SearchOutcome::LimitReached`].
///
/// # Examples
///
/// ```
/// use miniplan::search::SearchLimits;
/// use std::time::Duration;
///
/// let limits = SearchLimits {
///     time_budget: Some(Duration::from_secs(60)),
///     node_budget: Some(1_000_000),
///     memory_mb: None,
/// };
/// ```
#[derive(Debug, Clone)]
pub struct SearchLimits {
    /// Maximum wall-clock time for the search.
    ///
    /// Checked between expansions, so a search can overrun it by one expansion: one
    /// state's successor generation and heuristic evaluations. The width-based lifted
    /// planners also drain their open list once it is used up, which adds a little more.
    pub time_budget: Option<Duration>,
    /// Maximum number of nodes to expand.
    pub node_budget: Option<u64>,
    /// Maximum resident memory of the whole process, in mebibytes (MiB).
    ///
    /// Read from the operating system when the search starts and then after every 256
    /// expansions, so a search can grow past it by up to 256 expansions' worth of memory.
    /// It covers the search only: grounding or lifting runs before the search starts.
    /// Not enforced on platforms where the process's memory cannot be read.
    pub memory_mb: Option<u64>,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            time_budget: Some(Duration::from_secs(300)),
            node_budget: None,
            memory_mb: None,
        }
    }
}

/// The result of a search operation.
///
/// This enum is `#[non_exhaustive]` — use a wildcard arm (`_`) when matching.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum SearchOutcome {
    /// A valid plan was found.
    Plan(Plan, SearchStats),
    /// The task is provably unsolvable.
    Unsolvable(SearchStats),
    /// A search limit was reached before a conclusion could be drawn.
    LimitReached(SearchStats),
    /// An incomplete search (such as IW or SIW) gave up without a plan. Unlike
    /// [`SearchOutcome::Unsolvable`] this proves nothing: a plan may still exist.
    NoPlanFound(SearchStats),
}

/// Statistics collected during a search.
#[derive(Debug, Clone, Default)]
pub struct SearchStats {
    /// Number of states expanded (popped from the open list).
    pub nodes_expanded: u64,
    /// Number of states generated (successors created).
    pub nodes_generated: u64,
    /// Total cost of the found plan (0.0 if no plan).
    pub plan_cost: f64,
    /// Number of steps in the found plan (0 if no plan).
    pub plan_length: usize,
    /// Wall-clock time spent searching.
    pub elapsed: Duration,
}

/// A heuristic function for estimating the cost to reach the goal.
///
/// Implementors must be `Send + Sync` for use in multi-threaded contexts.
pub trait Heuristic: Send + Sync {
    /// A human-readable name for this heuristic.
    fn name(&self) -> &str;

    /// Estimate the cost from `state` to the goal in `task`.
    fn estimate(&self, task: &Task, state: &State) -> HValue;

    /// Return preferred operators for the current state (used by some planners).
    /// The default implementation returns an empty slice.
    fn preferred_ops(&self, _task: &Task, _state: &State) -> &[OpId] {
        &[]
    }
}

/// A search algorithm that can solve a planning task.
pub trait Planner: Send {
    /// A human-readable name for this planner.
    fn name(&self) -> &str;

    /// A short description of the algorithm.
    fn describe(&self) -> &'static str {
        ""
    }

    /// The capabilities this planner supports.
    fn capabilities(&self) -> PlannerCapabilities {
        PlannerCapabilities::CLASSICAL
    }

    /// Solve the given `task` within the specified `limits`.
    ///
    /// Running out of a limit is not an error; it yields [`SearchOutcome::LimitReached`].
    ///
    /// # Errors
    ///
    /// Returns an error if the planner cannot handle `task`, for example
    /// [`MiniplanError::UnsupportedConditionalEffects`] from the regression-based
    /// bidirectional planners.
    fn solve(&mut self, task: &Task, limits: &SearchLimits)
    -> Result<SearchOutcome, MiniplanError>;
}

/// A search algorithm that solves a [`LiftedTask`] without grounding it.
///
/// The lifted counterpart of [`Planner`]: the same names, capabilities and outcomes, but the
/// input is the lifted task built by [`lift`](crate::lifted::lift). Its plans name every step
/// in the grounder's format and carry no [`OpId`]s.
pub trait LiftedPlanner: Send {
    /// A human-readable name for this planner.
    fn name(&self) -> &str;

    /// A short description of the algorithm.
    fn describe(&self) -> &'static str {
        ""
    }

    /// The capabilities this planner supports.
    fn capabilities(&self) -> PlannerCapabilities {
        PlannerCapabilities::CLASSICAL
    }

    /// Solve the given `task` within the specified `limits`.
    ///
    /// Running out of a limit is not an error; it yields [`SearchOutcome::LimitReached`].
    ///
    /// # Errors
    ///
    /// Returns an error if the planner cannot handle `task`, for example a novelty table
    /// too large for the width-based planners.
    fn solve(
        &mut self,
        task: &LiftedTask,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError>;
}

/// Configuration options passed to planner/heuristic factories.
#[derive(Default, Clone)]
pub struct PlannerConfig {
    /// Key-value options. Interpretation depends on the planner.
    pub opts: rustc_hash::FxHashMap<String, String>,
}

/// A planner registered in the [`Registry`].
pub struct RegisteredPlanner {
    /// Unique name used to look up this planner.
    pub name: &'static str,
    /// Short description of the algorithm.
    pub description: &'static str,
    /// Capability flags.
    pub capabilities: PlannerCapabilities,
    /// Factory function that constructs a [`Planner`] instance.
    pub factory: PlannerFactory,
}

/// A lifted planner registered in the [`Registry`].
pub struct RegisteredLiftedPlanner {
    /// Unique name used to look up this planner.
    pub name: &'static str,
    /// Short description of the algorithm.
    pub description: &'static str,
    /// Capability flags.
    pub capabilities: PlannerCapabilities,
    /// Factory function that constructs a [`LiftedPlanner`] instance.
    pub factory: LiftedPlannerFactory,
}

/// A factory function type for constructing a [`LiftedPlanner`].
///
/// Takes a [`PlannerConfig`] and returns a boxed lifted planner or an error.
pub type LiftedPlannerFactory = std::sync::Arc<
    dyn Fn(&PlannerConfig) -> Result<Box<dyn LiftedPlanner>, MiniplanError> + Send + Sync,
>;

/// A heuristic registered in the [`Registry`].
pub struct RegisteredHeuristic {
    /// Unique name used to look up this heuristic.
    pub name: &'static str,
    /// Factory function that constructs a [`Heuristic`] instance.
    pub factory: HeuristicFactory,
}

/// A factory function type for constructing a [`Planner`].
///
/// Takes a [`PlannerConfig`] and returns a boxed planner or an error.
pub type PlannerFactory =
    std::sync::Arc<dyn Fn(&PlannerConfig) -> Result<Box<dyn Planner>, MiniplanError> + Send + Sync>;

/// A factory function type for constructing a [`Heuristic`].
///
/// Takes a [`PlannerConfig`] and returns a boxed heuristic or an error.
pub type HeuristicFactory = std::sync::Arc<
    dyn Fn(&PlannerConfig) -> Result<Box<dyn Heuristic>, MiniplanError> + Send + Sync,
>;

/// A registry of planners and heuristics.
///
/// Use [`Registry::with_builtins`] to create a registry with all built-in
/// algorithms, then add custom ones with [`register_planner`](Self::register_planner)
/// and [`register_heuristic`](Self::register_heuristic).
pub struct Registry {
    /// Registered planners by [`RegisteredPlanner::name`]. A later registration under the
    /// same name replaces the earlier one.
    planners: rustc_hash::FxHashMap<String, RegisteredPlanner>,
    /// Registered lifted planners by [`RegisteredLiftedPlanner::name`]. A later registration
    /// under the same name replaces the earlier one.
    lifted_planners: rustc_hash::FxHashMap<String, RegisteredLiftedPlanner>,
    /// Registered heuristics by [`RegisteredHeuristic::name`]. A later registration under
    /// the same name replaces the earlier one.
    heuristics: rustc_hash::FxHashMap<String, RegisteredHeuristic>,
}

impl Registry {
    /// Create a registry populated with all built-in planners and heuristics.
    #[must_use]
    pub fn with_builtins() -> Self {
        let mut r = Self {
            planners: rustc_hash::FxHashMap::default(),
            lifted_planners: rustc_hash::FxHashMap::default(),
            heuristics: rustc_hash::FxHashMap::default(),
        };
        r.register_builtins();
        r
    }

    /// Registers every built-in planner and heuristic.
    fn register_builtins(&mut self) {
        self.register_builtin_planners();
        for planner in lifted::builtin_lifted_planners() {
            self.register_lifted_planner(planner);
        }

        self.register_builtin_heuristics();
    }

    /// Registers the built-in unidirectional planners, then the bidirectional ones, then the
    /// partial-order planner.
    fn register_builtin_planners(&mut self) {
        self.register_planner(RegisteredPlanner {
            name: "bfs",
            description: "Breadth-first search",
            capabilities: PlannerCapabilities::CLASSICAL | PlannerCapabilities::NEGATIVE_PRECONDS,
            factory: std::sync::Arc::new(|_cfg| Ok(Box::new(Bfs::new()))),
        });

        self.register_planner(RegisteredPlanner {
            name: "astar",
            description: "A* search with pluggable heuristic",
            capabilities: PlannerCapabilities::CLASSICAL
                | PlannerCapabilities::NEGATIVE_PRECONDS
                | PlannerCapabilities::CONDITIONAL_EFFECTS
                | PlannerCapabilities::ACTION_COSTS,
            factory: std::sync::Arc::new(|cfg| Ok(Box::new(Astar::new(heuristic_option(cfg)?)))),
        });

        self.register_planner(RegisteredPlanner {
            name: "gbfs",
            description: "Greedy best-first search",
            capabilities: PlannerCapabilities::CLASSICAL
                | PlannerCapabilities::NEGATIVE_PRECONDS
                | PlannerCapabilities::CONDITIONAL_EFFECTS,
            factory: std::sync::Arc::new(|cfg| Ok(Box::new(Gbfs::new(heuristic_option(cfg)?)))),
        });

        self.register_bidirectional_planners();

        self.register_planner(RegisteredPlanner {
            name: "pop",
            description: "Partial-order causal-link planner (plan-space search)",
            capabilities: PlannerCapabilities::CLASSICAL
                | PlannerCapabilities::NEGATIVE_PRECONDS
                | PlannerCapabilities::ACTION_COSTS,
            factory: std::sync::Arc::new(|cfg| {
                let ranking = match cfg.opts.get("heuristic") {
                    None => PopRanking::default(),
                    Some(name) => PopRanking::from_name(name)?,
                };
                Ok(Box::new(Pop::new(ranking)))
            }),
        });
    }

    /// Registers the built-in bidirectional planners.
    fn register_bidirectional_planners(&mut self) {
        let cost_aware = PlannerCapabilities::CLASSICAL
            | PlannerCapabilities::NEGATIVE_PRECONDS
            | PlannerCapabilities::ACTION_COSTS;

        self.register_planner(RegisteredPlanner {
            name: "bibfs-uc",
            description: "Bidirectional BFS (uniform-cost, not cost-aware)",
            capabilities: PlannerCapabilities::CLASSICAL | PlannerCapabilities::NEGATIVE_PRECONDS,
            factory: std::sync::Arc::new(|_cfg| Ok(Box::new(BibfsUc::new()))),
        });

        self.register_planner(RegisteredPlanner {
            name: "bidij",
            description: "Bidirectional Dijkstra (cost-aware)",
            capabilities: cost_aware,
            factory: std::sync::Arc::new(|_cfg| Ok(Box::new(BiDij::new()))),
        });

        self.register_planner(RegisteredPlanner {
            name: "nbs",
            description: "Near-Optimal Bidirectional Search (Chen et al. 2017)",
            capabilities: cost_aware,
            factory: std::sync::Arc::new(|cfg| Ok(Box::new(Nbs::new(heuristic_option(cfg)?)))),
        });

        self.register_planner(RegisteredPlanner {
            name: "bae",
            description: "Bidirectional A* with Error (BAE*, Sadhukhan 2013)",
            capabilities: cost_aware,
            factory: std::sync::Arc::new(|cfg| Ok(Box::new(Bae::new(heuristic_option(cfg)?)))),
        });
    }

    /// Registers the built-in heuristics under their command-line names.
    fn register_builtin_heuristics(&mut self) {
        for (name, make) in BUILTIN_HEURISTICS {
            self.register_heuristic(RegisteredHeuristic {
                name,
                factory: std::sync::Arc::new(move |_cfg| Ok(make())),
            });
        }
    }

    /// Register a planner in this registry.
    pub fn register_planner(&mut self, r: RegisteredPlanner) {
        self.planners.insert(r.name.to_owned(), r);
    }

    /// Register a lifted planner in this registry.
    pub fn register_lifted_planner(&mut self, r: RegisteredLiftedPlanner) {
        self.lifted_planners.insert(r.name.to_owned(), r);
    }

    /// Register a heuristic in this registry.
    pub fn register_heuristic(&mut self, r: RegisteredHeuristic) {
        self.heuristics.insert(r.name.to_owned(), r);
    }

    /// Build a planner instance by name.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::InvalidPlanner`] if no planner is registered under `name`,
    /// or whatever error the planner's factory returns for `cfg`.
    pub fn build_planner(
        &self,
        name: &str,
        cfg: &PlannerConfig,
    ) -> Result<Box<dyn Planner>, MiniplanError> {
        let registered = self
            .planners
            .get(name)
            .ok_or_else(|| MiniplanError::InvalidPlanner(name.to_owned()))?;

        (registered.factory)(cfg)
    }

    /// Build a heuristic instance by name.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::InvalidHeuristic`] if no heuristic is registered under
    /// `name`, or whatever error the heuristic's factory returns for `cfg`.
    pub fn build_heuristic(
        &self,
        name: &str,
        cfg: &PlannerConfig,
    ) -> Result<Box<dyn Heuristic>, MiniplanError> {
        let registered = self
            .heuristics
            .get(name)
            .ok_or_else(|| MiniplanError::InvalidHeuristic(name.to_owned()))?;

        (registered.factory)(cfg)
    }

    /// Iterate over all registered planners.
    pub fn planners(&self) -> impl Iterator<Item = &RegisteredPlanner> {
        self.planners.values()
    }

    /// Build a lifted planner instance by name.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::InvalidPlanner`] if no lifted planner is registered under
    /// `name`, or whatever error the planner's factory returns for `cfg`.
    pub fn build_lifted_planner(
        &self,
        name: &str,
        cfg: &PlannerConfig,
    ) -> Result<Box<dyn LiftedPlanner>, MiniplanError> {
        let registered = self
            .lifted_planners
            .get(name)
            .ok_or_else(|| MiniplanError::InvalidPlanner(name.to_owned()))?;

        (registered.factory)(cfg)
    }

    /// Iterate over all registered lifted planners.
    pub fn lifted_planners(&self) -> impl Iterator<Item = &RegisteredLiftedPlanner> {
        self.lifted_planners.values()
    }

    /// Iterate over all registered heuristics.
    pub fn heuristics(&self) -> impl Iterator<Item = &RegisteredHeuristic> {
        self.heuristics.values()
    }
}

/// Builds one built-in heuristic.
type MakeHeuristic = fn() -> Box<dyn Heuristic>;

/// The built-in heuristics by command-line name, with a constructor for each.
///
/// The registry registers exactly these, and the built-in heuristic planners accept exactly
/// these names (see [`heuristic_option`]).
const BUILTIN_HEURISTICS: [(&str, MakeHeuristic); 6] = [
    ("blind", || Box::new(BlindHeuristic)),
    ("goal-count", || Box::new(GoalCountHeuristic)),
    ("hadd", || Box::new(HAdd)),
    ("hmax", || Box::new(HMax)),
    ("hff", || Box::new(HFF)),
    ("zero", || Box::new(HZero)),
];

/// The forward heuristic named by the `heuristic` option of `cfg`, used by the built-in
/// heuristic planners (`astar`, `gbfs`, `nbs`, `bae`).
///
/// Accepts every name in [`BUILTIN_HEURISTICS`]; without the option it is [`HFF`].
///
/// # Errors
///
/// Returns [`MiniplanError::InvalidHeuristic`] for any other name.
fn heuristic_option(cfg: &PlannerConfig) -> Result<Box<dyn Heuristic>, MiniplanError> {
    match cfg.opts.get("heuristic") {
        None => Ok(Box::new(HFF)),
        Some(name) => BUILTIN_HEURISTICS
            .iter()
            .find(|(builtin, _)| builtin == name)
            .map(|(_, make)| make())
            .ok_or_else(|| MiniplanError::InvalidHeuristic(name.clone())),
    }
}

/// High-level solver that combines a [`Registry`] with [`SearchLimits`].
///
/// # Examples
///
/// ```
/// use miniplan::search::{Solver, PlannerChoice, PlannerKind, PlannerConfig, SearchLimits};
///
/// let solver = Solver::new();
/// let choice = PlannerChoice::new(PlannerKind::Bfs);
/// let limits = SearchLimits::default();
/// // solver.solve_task(&task, &choice, &limits); // needs a Task
/// ```
pub struct Solver {
    /// The registry of available planners and heuristics.
    pub registry: Registry,
}

impl Default for Solver {
    fn default() -> Self {
        Self {
            registry: Registry::with_builtins(),
        }
    }
}

impl Solver {
    /// Create a new solver with the built-in registry.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Solve a task using the specified planner choice.
    ///
    /// # Errors
    ///
    /// Returns an error if the chosen planner cannot be built (see
    /// [`Registry::build_planner`]) or rejects `task` (see [`Planner::solve`]).
    pub fn solve_task(
        &self,
        task: &Task,
        choice: &PlannerChoice,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let mut planner = self
            .registry
            .build_planner(choice.kind.name(), &choice.config)?;

        planner.solve(task, limits)
    }

    /// Solve a lifted task using the specified lifted planner choice.
    ///
    /// # Errors
    ///
    /// Returns an error if the chosen lifted planner cannot be built (see
    /// [`Registry::build_lifted_planner`]) or rejects `task` (see [`LiftedPlanner::solve`]).
    pub fn solve_lifted_task(
        &self,
        task: &LiftedTask,
        choice: &PlannerChoice,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        let mut planner = self
            .registry
            .build_lifted_planner(choice.kind.name(), &choice.config)?;

        planner.solve(task, limits)
    }

    /// Solve a parsed PDDL problem: lift it for a lifted planner, ground it otherwise.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`lift`](crate::lifted::lift) or
    /// [`ground`](crate::ground::ground), of building the planner, and of its `solve`.
    ///
    /// # Examples
    ///
    /// ```
    /// use miniplan::pddl_io::load_combined_str;
    /// use miniplan::search::{PlannerChoice, PlannerKind, SearchLimits, SearchOutcome, Solver};
    ///
    /// let (domain, problem) = load_combined_str(
    ///     "(define (domain d) (:requirements :strips) (:predicates (a) (b))
    ///        (:action go :parameters () :precondition (a) :effect (and (b) (not (a)))))
    ///      (define (problem p) (:domain d) (:init (a)) (:goal (b)))",
    /// )
    /// .unwrap();
    ///
    /// let solver = Solver::new();
    /// for kind in [PlannerKind::Bfs, PlannerKind::LiftedBfs] {
    ///     let outcome = solver
    ///         .solve_pddl(&domain, &problem, &PlannerChoice::new(kind), &SearchLimits::default())
    ///         .unwrap();
    ///     assert!(matches!(outcome, SearchOutcome::Plan(plan, _) if plan.len() == 1));
    /// }
    /// ```
    pub fn solve_pddl(
        &self,
        domain: &pddl::Domain,
        problem: &pddl::Problem,
        choice: &PlannerChoice,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        if choice.kind.is_lifted() {
            let task = crate::lifted::lift(domain, problem)?;

            self.solve_lifted_task(&task, choice, limits)
        } else {
            let task = crate::ground::ground(domain, problem)?;

            self.solve_task(&task, choice, limits)
        }
    }
}

/// Built-in planner types.
///
/// Use these variants to select a planner in a type-safe way.
/// Each variant corresponds to a planner registered in [`Registry::with_builtins`].
///
/// # Examples
///
/// ```
/// use miniplan::search::PlannerKind;
///
/// let kind: PlannerKind = "astar".parse().unwrap();
/// assert_eq!(kind, PlannerKind::Astar);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlannerKind {
    /// Breadth-first search.
    Bfs,
    /// A* search with pluggable heuristic.
    Astar,
    /// Greedy best-first search.
    Gbfs,
    /// Bidirectional BFS (uniform-cost, not cost-aware).
    BibfsUc,
    /// Bidirectional Dijkstra (cost-aware).
    BiDij,
    /// Near-Optimal Bidirectional Search (Chen et al. 2017).
    Nbs,
    /// Bidirectional A* with Error (BAE*, Sadhukhan 2013).
    Bae,
    /// Partial-order causal-link planner (plan-space search).
    Pop,
    /// Lifted breadth-first search (no grounding).
    LiftedBfs,
    /// Lifted greedy best-first search (no grounding).
    LiftedGbfs,
    /// Lifted A* search (no grounding).
    LiftedAstar,
    /// Lifted IW(k), incomplete (no grounding).
    LiftedIw,
    /// Lifted serialized IW, incomplete (no grounding).
    LiftedSiw,
    /// Lifted best-first width search BFWS(f5) (no grounding).
    LiftedBfws,
}

impl std::fmt::Display for PlannerKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlannerKind::Bfs => write!(f, "bfs"),
            PlannerKind::Astar => write!(f, "astar"),
            PlannerKind::Gbfs => write!(f, "gbfs"),
            PlannerKind::BibfsUc => write!(f, "bibfs-uc"),
            PlannerKind::BiDij => write!(f, "bidij"),
            PlannerKind::Nbs => write!(f, "nbs"),
            PlannerKind::Bae => write!(f, "bae"),
            PlannerKind::Pop => write!(f, "pop"),
            PlannerKind::LiftedBfs => write!(f, "lifted-bfs"),
            PlannerKind::LiftedGbfs => write!(f, "lifted-gbfs"),
            PlannerKind::LiftedAstar => write!(f, "lifted-astar"),
            PlannerKind::LiftedIw => write!(f, "lifted-iw"),
            PlannerKind::LiftedSiw => write!(f, "lifted-siw"),
            PlannerKind::LiftedBfws => write!(f, "lifted-bfws"),
        }
    }
}

impl std::str::FromStr for PlannerKind {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s {
            "bfs" => Ok(PlannerKind::Bfs),
            "astar" => Ok(PlannerKind::Astar),
            "gbfs" => Ok(PlannerKind::Gbfs),
            "bibfs-uc" => Ok(PlannerKind::BibfsUc),
            "bidij" => Ok(PlannerKind::BiDij),
            "nbs" => Ok(PlannerKind::Nbs),
            "bae" => Ok(PlannerKind::Bae),
            "pop" => Ok(PlannerKind::Pop),
            "lifted-bfs" => Ok(PlannerKind::LiftedBfs),
            "lifted-gbfs" => Ok(PlannerKind::LiftedGbfs),
            "lifted-astar" => Ok(PlannerKind::LiftedAstar),
            "lifted-iw" => Ok(PlannerKind::LiftedIw),
            "lifted-siw" => Ok(PlannerKind::LiftedSiw),
            "lifted-bfws" => Ok(PlannerKind::LiftedBfws),
            _ => Err(format!(
                "unknown planner: {s} (expected one of: bfs, astar, gbfs, bibfs-uc, bidij, nbs, bae, pop, \
                 lifted-bfs, lifted-gbfs, lifted-astar, lifted-iw, lifted-siw, lifted-bfws)"
            )),
        }
    }
}

impl PlannerKind {
    /// Returns the registry name for this planner kind.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            PlannerKind::Bfs => "bfs",
            PlannerKind::Astar => "astar",
            PlannerKind::Gbfs => "gbfs",
            PlannerKind::BibfsUc => "bibfs-uc",
            PlannerKind::BiDij => "bidij",
            PlannerKind::Nbs => "nbs",
            PlannerKind::Bae => "bae",
            PlannerKind::Pop => "pop",
            PlannerKind::LiftedBfs => "lifted-bfs",
            PlannerKind::LiftedGbfs => "lifted-gbfs",
            PlannerKind::LiftedAstar => "lifted-astar",
            PlannerKind::LiftedIw => "lifted-iw",
            PlannerKind::LiftedSiw => "lifted-siw",
            PlannerKind::LiftedBfws => "lifted-bfws",
        }
    }

    /// Whether this planner searches a lifted task (see [`Solver::solve_pddl`]) instead of a
    /// grounded one.
    #[must_use]
    pub fn is_lifted(&self) -> bool {
        matches!(
            self,
            PlannerKind::LiftedBfs
                | PlannerKind::LiftedGbfs
                | PlannerKind::LiftedAstar
                | PlannerKind::LiftedIw
                | PlannerKind::LiftedSiw
                | PlannerKind::LiftedBfws
        )
    }
}

/// Selects which planner and heuristic to use for a solve operation.
///
/// # Examples
///
/// ```
/// use miniplan::search::{PlannerChoice, PlannerKind};
///
/// let choice = PlannerChoice::new(PlannerKind::Astar);
/// assert_eq!(choice.kind, PlannerKind::Astar);
/// ```
pub struct PlannerChoice {
    /// The planner to use.
    pub kind: PlannerKind,
    /// Optional heuristic name (used by heuristic-driven planners).
    pub heuristic: Option<String>,
    /// Configuration options passed to the planner factory.
    pub config: PlannerConfig,
}

impl PlannerChoice {
    /// Create a new planner choice with just a planner kind.
    #[must_use]
    pub fn new(kind: PlannerKind) -> Self {
        Self {
            kind,
            heuristic: None,
            config: PlannerConfig::default(),
        }
    }
}
