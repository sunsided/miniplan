//! Proofs that no plan is cheaper than a given cost, or that there is no plan at all.
//!
//! A [`BoundProof`] is checked by [`VeriPB`](https://gitlab.com/MIAOresearch/software/VeriPB),
//! a proof checker for pseudo-Boolean formulas, which knows nothing about planning. A plan of
//! cost `B` together with a proof that every plan costs at least `B` is an optimal plan, and
//! no search algorithm has to be trusted for that.
//!
//! # How it works
//!
//! The proof is an *invariant*: a property of a state and of the cost spent to reach it, such
//! that
//!
//! 1. the initial state has it at cost 0,
//! 2. every operator preserves it, as long as the cost stays below `B`, and
//! 3. no goal state has it at a cost below `B`.
//!
//! By induction over its steps, a plan then costs at least `B`. The formula says that one of
//! the three is violated, and the derivation shows that this is a contradiction.
//!
//! ```mermaid
//! flowchart LR
//!     T[Task and bound] --> I[Invariant]
//!     I --> F[Formula, .opb]
//!     I --> D[Derivation, .pbp]
//!     F --> V{{VeriPB}}
//!     D --> V
//! ```
//!
//! The invariant depends on the task and the bound only, not on the planner that found the
//! bound. It is a disjunction of two kinds of regions. A *closed* region is a single state,
//! reached at some cost or above. A *barrier* covers all states from which the h^max heuristic
//! shows that the bound cannot be missed. This generalizes the A* certificates of Dold et al.,
//! *Pseudo-Boolean Proof Logging for Optimal Classical Planning* (ICAPS 2025).
//!
//! # What has to be trusted
//!
//! `VeriPB` checks the derivation, but the formula has to state the right thing: its first part
//! must describe the task, and its second part must define the same property before and after
//! a step. `scripts/verify_proof.py` in the repository checks the second part. The first part
//! is as reliable as the grounder.

mod derivation;
mod encoding;
mod invariant;
mod writer;

use std::time::Instant;

use crate::error::MiniplanError;
use crate::finite_domain::reject_numeric;
use crate::limits::SetupLimits;
use crate::search::SearchLimits;
use crate::task::Task;

use invariant::Invariant;

/// A lower bound on the cost of every plan, with the evidence for `VeriPB`.
///
/// Write both parts to files and run `veripb FORMULA DERIVATION` to check them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoundProof {
    /// The claim in the OPB format. It is unsatisfiable exactly if the invariant holds.
    pub formula: String,
    /// The derivation of a contradiction from [`BoundProof::formula`], in version 3 of the
    /// `VeriPB` proof format.
    pub derivation: String,
}

/// Proves that the operators of every plan of `task` cost at least `bound` together. Returns
/// `None` if a plan is cheaper.
///
/// `bound` counts in the units of [`Task::metric`], like [`Operator::cost`]:
/// [`Metric::plan_cost`] turns it into a value of the metric.
///
/// [`Operator::cost`]: crate::task::Operator::cost
/// [`Metric::plan_cost`]: crate::task::Metric::plan_cost
///
/// The states to visit are about those of an A* search with h^max up to `bound`, whichever
/// planner found the bound. The derivation can take hundreds of megabytes. `limits` apply to this work alone; [`SearchLimits::node_budget`] is ignored.
///
/// # Errors
///
/// Returns [`MiniplanError::SearchLimit`] once the time or memory of `limits` is used up, and
/// [`MiniplanError::Unsupported`] if `task` has axioms or comparisons.
///
/// # Examples
///
/// ```
/// use miniplan::ground::ground;
/// use miniplan::pddl_io::load_combined_str;
/// use miniplan::proof::prove_lower_bound;
/// use miniplan::search::SearchLimits;
///
/// let (domain, problem) = load_combined_str(
///     "(define (domain d) (:predicates (a) (b))
///        (:action go :parameters () :precondition (a) :effect (b)))
///      (define (problem p) (:domain d) (:init (a)) (:goal (b)))",
/// )
/// .unwrap();
/// let task = ground(&domain, &problem).unwrap();
/// let limits = SearchLimits::default();
///
/// assert!(prove_lower_bound(&task, 1, &limits).unwrap().is_some());
/// assert!(prove_lower_bound(&task, 2, &limits).unwrap().is_none());
/// ```
pub fn prove_lower_bound(
    task: &Task,
    bound: u64,
    limits: &SearchLimits,
) -> Result<Option<BoundProof>, MiniplanError> {
    reject_numeric(task)?;
    if !task.axioms.is_empty() {
        return Err(MiniplanError::Unsupported(
            "derived predicates that actions change, in proofs".into(),
        ));
    }

    let limits = SetupLimits::new(limits, Instant::now());
    let Some(invariant) = Invariant::new(task, bound, &limits)? else {
        return Ok(None);
    };

    let (formula, constraint_counts) = encoding::formula(task, &invariant);
    let derivation = derivation::derivation(task, &invariant, &constraint_counts, &limits)?;

    Ok(Some(BoundProof {
        formula,
        derivation,
    }))
}

/// Proves that `task` has no plan. Returns `None` if it has one.
///
/// The formula describes the task with every operator free of charge and claims that a plan
/// costs at least 1. Since a plan would cost 0 there, no plan exists.
///
/// # Errors
///
/// Returns the errors of [`prove_lower_bound`].
pub fn prove_unsolvable(
    task: &Task,
    limits: &SearchLimits,
) -> Result<Option<BoundProof>, MiniplanError> {
    let mut free = task.clone();
    for op in &mut free.operators {
        op.cost = 0;
    }

    prove_lower_bound(&free, 1, limits)
}

#[cfg(test)]
mod tests;
