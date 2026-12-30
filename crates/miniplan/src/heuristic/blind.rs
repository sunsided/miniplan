//! The blind heuristic: goal test only.

use crate::search::HValue;
use crate::search::Heuristic;
use crate::task::{State, Task};

/// A blind heuristic that returns 0 at the goal and 1 otherwise.
///
/// It is admissible only if every operator costs at least 1. With cheaper operators, such as
/// free ones, it overestimates and A* may return a plan that is not the cheapest; use
/// [`HZero`](crate::heuristic::HZero) there.
///
/// # Examples
///
/// ```
/// use miniplan::heuristic::BlindHeuristic;
/// use miniplan::search::Heuristic;
///
/// assert_eq!(BlindHeuristic.name(), "blind");
/// ```
pub struct BlindHeuristic;

impl Heuristic for BlindHeuristic {
    fn name(&self) -> &'static str {
        "blind"
    }

    fn estimate(&self, task: &Task, state: &State) -> HValue {
        if state.satisfies(&task.goal_pos, &task.goal_neg) {
            HValue(0.0)
        } else {
            HValue(1.0)
        }
    }
}
