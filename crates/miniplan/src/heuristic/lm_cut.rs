//! The landmark-cut heuristic, computed by [`planning_heuristics::LmCut`].

use std::cell::RefCell;

use planning_heuristics::LmCut;

use crate::finite_domain::{Encoding, NONE, negated_facts};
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
        let encoding = relaxed_encoding(task);
        let lm_cut = RefCell::new(LmCut::new(&encoding.task));

        Box::new(move |state| {
            lm_cut
                .borrow_mut()
                .value(&encoding.state(state))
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
fn relaxed_encoding(task: &Task) -> Encoding {
    let negated = negated_facts(task);
    let mut encoding = Encoding::two_valued(task);
    for op in &mut encoding.task.operators {
        op.eff
            .retain(|effect| effect.fact.value != NONE || negated.0.contains(effect.fact.var));
    }

    encoding
}
