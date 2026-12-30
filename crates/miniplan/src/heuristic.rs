//! Heuristic functions for estimating distance to goal.
//!
//! Heuristics are used by planners like A*, GBFS, NBS, and BAE* to guide
//! their search. Each heuristic implements the [`Heuristic`] trait.
//!
//! # Available heuristics
//!
//! - [`BlindHeuristic`] — returns 0 at goal, 1 otherwise; admissible if every action costs at least 1.
//! - [`GoalCountHeuristic`] — counts unsatisfied goal facts.
//! - [`HAdd`] — additive heuristic (Bonet & Geffner, 2001).
//! - [`HMax`] — max heuristic (Bonet & Geffner, 2001).
//! - [`HFF`] — FF heuristic (Hoffmann & Nebel, 2001).
//! - [`HLmCut`] — landmark-cut heuristic (Helmert & Domshlak, 2009); admissible.
//! - [`HScp`] — saturated cost partitioning over projections (Seipp et al., 2020); admissible.
//! - [`HZero`] — always returns 0 (uninformed).
//!
//! # Examples
//!
//! ```
//! use miniplan::heuristic::HFF;
//! use miniplan::search::Heuristic;
//!
//! assert_eq!(HFF.name(), "hff");
//! ```

mod blind;
mod goal_count;
mod lm_cut;
mod relaxed;
mod scp;
mod zero;

pub use blind::BlindHeuristic;
pub use goal_count::GoalCountHeuristic;
pub use lm_cut::HLmCut;
pub use relaxed::{HAdd, HFF, HMax};
pub use scp::HScp;
pub use zero::HZero;

pub use crate::search::Heuristic;

pub(crate) use relaxed::{
    rpg_add_fact_costs, rpg_backward_fact_costs, rpg_fact_costs, rpg_max_fact_costs,
};
