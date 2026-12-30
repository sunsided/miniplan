//! The landmark-cut heuristic, computed by [`planning_heuristics::LmCut`].

use std::cell::RefCell;

use planning_heuristics::LmCut;

use crate::finite_domain::{TRUE, encode, encode_state};
use crate::search::{HValue, Heuristic, PreparedHeuristic};
use crate::task::{State, Task};

/// The LM-cut heuristic (Helmert & Domshlak, 2009).
///
/// Sums the costs of disjoint sets of operators of which every plan needs at least one.
/// Admissible and never below [`HMax`](crate::heuristic::HMax), usually far above it, but
/// slower per state. Unlike the other relaxed heuristics it takes negative conditions into
/// account.
///
/// Not consistent: the estimate can drop by more than the cost of a step. The planners stay
/// optimal with it, because they expand a state again when they reach it more cheaply.
///
/// # Examples
///
/// ```
/// use miniplan::heuristic::HLmCut;
/// use miniplan::search::Heuristic;
///
/// assert_eq!(HLmCut.name(), "lmcut");
/// ```
pub struct HLmCut;

impl Heuristic for HLmCut {
    fn name(&self) -> &'static str {
        "lmcut"
    }

    fn estimate(&self, task: &Task, state: &State) -> HValue {
        self.prepare(task)(state)
    }

    fn prepare<'a>(&'a self, task: &'a Task) -> PreparedHeuristic<'a> {
        let lm_cut = RefCell::new(LmCut::new(&relaxed_encoding(task)));

        Box::new(move |state| {
            lm_cut
                .borrow_mut()
                .value(&encode_state(state))
                .map_or(HValue::INFINITY, |cost| {
                    #[expect(
                        clippy::cast_precision_loss,
                        reason = "exact below 2^53, far above any sum of `u32` costs in a plan"
                    )]
                    HValue(cost as f64)
                })
        })
    }
}

/// `task` in SAS+ without the deletes that no condition reads.
///
/// The relaxation never undoes a fact, so such a delete cannot help. Dropping it halves the
/// work on tasks without negative conditions.
fn relaxed_encoding(task: &Task) -> sas_plus::Task {
    let mut forbidden = task.goal_neg.0.clone();
    for op in &task.operators {
        forbidden.union_with(&op.pre_neg.0);
        for cond in &op.conditional {
            forbidden.union_with(&cond.cond_neg.0);
        }
    }

    let mut encoded = encode(task);
    for op in &mut encoded.operators {
        op.eff
            .retain(|effect| effect.fact.value == TRUE || forbidden.contains(effect.fact.var));
    }

    encoded
}
