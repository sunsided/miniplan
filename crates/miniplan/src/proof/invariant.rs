//! The search for an [`Invariant`] that rules out plans below a cost bound.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use rustc_hash::FxHashMap;

use crate::error::MiniplanError;
use crate::heuristic::rpg_max_fact_costs;
use crate::limits::SetupLimits;
use crate::search::successors::SuccessorIndex;
use crate::task::{OpId, State, Task};

/// A set of pairs of a state and a cost that holds the initial state at cost 0, that no
/// operator leaves while the cost is below [`Invariant::bound`], and that holds no goal state
/// below that cost.
pub(super) struct Invariant {
    /// Every plan costs at least this much.
    pub(super) bound: u64,
    /// The regions of single states.
    pub(super) closed: Vec<Closed>,
    /// The regions around states whose h^max estimate reaches the bound.
    pub(super) barriers: Vec<Barrier>,
}

/// One part of an [`Invariant`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Region {
    /// An index into [`Invariant::closed`].
    Closed(usize),
    /// An index into [`Invariant::barriers`].
    Barrier(usize),
}

/// The region of one state at [`Closed::cost`] or above.
pub(super) struct Closed {
    /// The state.
    pub(super) state: State,
    /// The cost of the cheapest path to the state. Below the bound.
    pub(super) cost: u64,
    /// The operators that apply in the state and stay below the bound, each with a region
    /// that holds the result.
    pub(super) steps: Vec<(OpId, Region)>,
    /// The costs of the other operators that apply. They reach the bound.
    pub(super) too_expensive: Vec<u32>,
}

/// The region of every state whose facts are all affordable: a fact holds only at its
/// [`Barrier::level`] or above.
pub(super) struct Barrier {
    /// The least cost in the region. Below the bound.
    pub(super) base: u64,
    /// The level of each fact, by fact index: at least [`Barrier::base`], at most the bound.
    /// A fact at the bound holds nowhere in the region.
    pub(super) level: Vec<u64>,
}

impl Barrier {
    /// The barrier around `state` at `cost`, from the h^max costs of the facts there. `None`
    /// if the heuristic does not show that a plan through `state` costs `bound`.
    ///
    /// With `h` as the estimate for the state, capped at `bound`, a fact of cost `v` gets the
    /// level `bound - h + min(v, h)`. Some goal fact then has the level `bound`. An effect
    /// raises the largest level of its conditions by the operator's cost at most.
    fn around(cost: u64, bound: u64, fact_costs: &[f64], goal: &State) -> Option<Self> {
        let capped = |cost: f64| capped_cost(cost, bound);
        let estimate = goal.0.ones().map(|fact| capped(fact_costs[fact])).max()?;
        let base = bound - estimate;
        if base > cost {
            return None;
        }

        let level = fact_costs
            .iter()
            .map(|&cost| base + capped(cost).min(estimate))
            .collect();

        Some(Self { base, level })
    }

    /// Whether the region holds `state` at `cost`.
    fn contains(&self, state: &State, cost: u64) -> bool {
        self.base <= cost && state.0.ones().all(|fact| self.level[fact] <= cost)
    }

    /// The facts above the base with their levels, in fact order.
    pub(super) fn raised(&self) -> impl Iterator<Item = (usize, u64)> + '_ {
        let levels = self.level.iter().copied().enumerate();
        levels.filter(|&(_, level)| level > self.base)
    }
}

/// The relaxed cost `cost` as an integer of at most `bound`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "h^max costs are sums of u32 costs or infinite, and the cast saturates"
)]
fn capped_cost(cost: f64, bound: u64) -> u64 {
    (cost as u64).min(bound)
}

impl Invariant {
    /// Finds an invariant for `bound`, or returns `None` if a plan of `task` is cheaper.
    ///
    /// Visits the states below `bound` in the order of their cost. A state inside a known
    /// barrier needs nothing. Otherwise it gets a barrier of its own if h^max allows, and is
    /// closed and expanded if not.
    ///
    /// # Errors
    ///
    /// Returns the error of [`SetupLimits::check`].
    pub(super) fn new(
        task: &Task,
        bound: u64,
        limits: &SetupLimits,
    ) -> Result<Option<Self>, MiniplanError> {
        let index = SuccessorIndex::new(task);
        let fact_costs = rpg_max_fact_costs(task);
        let mut exploration = Exploration::new(bound);
        exploration.reach(task.init.clone(), 0);

        while let Some((state, cost)) = exploration.next() {
            limits.check()?;
            if exploration.is_covered(&state, cost) {
                continue;
            }

            if state.satisfies(&task.goal_pos, &task.goal_neg) {
                return Ok(None);
            }

            let costs = fact_costs(&state);
            if let Some(barrier) = Barrier::around(cost, bound, &costs, &task.goal_pos) {
                exploration.add_barrier(&state, barrier);
            } else {
                exploration.close(state, cost, &index);
            }
        }

        Ok(Some(exploration.finish(&index)))
    }
}

/// The state of one run of [`Invariant::new`].
struct Exploration {
    /// The regions so far. [`Closed::steps`] stay empty until [`Exploration::finish`].
    invariant: Invariant,
    /// The numbers of the states that wait for their turn, cheapest first.
    queue: BinaryHeap<Reverse<(u64, usize)>>,
    /// The number of each state reached below the bound.
    numbers: FxHashMap<State, usize>,
    /// What is known about each state, by number.
    reached: Vec<Reached>,
}

/// A state reached below the bound.
struct Reached {
    /// The state.
    state: State,
    /// The cost of the cheapest path so far.
    cost: u64,
    /// The region that holds the state at its cost, once it had its turn.
    region: Option<Region>,
}

impl Exploration {
    /// An exploration that has reached no state yet.
    fn new(bound: u64) -> Self {
        Self {
            invariant: Invariant {
                bound,
                closed: Vec::new(),
                barriers: Vec::new(),
            },
            queue: BinaryHeap::new(),
            numbers: FxHashMap::default(),
            reached: Vec::new(),
        }
    }

    /// Queues `state` if `cost` is below the bound and the cheapest so far.
    fn reach(&mut self, state: State, cost: u64) {
        if cost >= self.invariant.bound {
            return;
        }

        let number = match self.numbers.get(&state) {
            Some(&number) if self.reached[number].cost <= cost => return,
            Some(&number) => number,
            None => {
                self.numbers.insert(state.clone(), self.reached.len());
                self.reached.push(Reached {
                    state,
                    cost,
                    region: None,
                });
                self.reached.len() - 1
            }
        };

        self.reached[number].cost = cost;
        self.queue.push(Reverse((cost, number)));
    }

    /// Takes the cheapest state without a region out of the queue.
    fn next(&mut self) -> Option<(State, u64)> {
        while let Some(Reverse((cost, number))) = self.queue.pop() {
            let reached = &self.reached[number];
            if reached.cost == cost && reached.region.is_none() {
                return Some((reached.state.clone(), cost));
            }
        }

        None
    }

    /// Whether a known barrier holds `state` at `cost`. Assigns the barrier to the state if
    /// so.
    fn is_covered(&mut self, state: &State, cost: u64) -> bool {
        let barriers = &self.invariant.barriers;
        let Some(barrier) = barriers.iter().rposition(|b| b.contains(state, cost)) else {
            return false;
        };
        self.assign(state, Region::Barrier(barrier));

        true
    }

    /// Adds `barrier`, which holds `state`.
    fn add_barrier(&mut self, state: &State, barrier: Barrier) {
        self.assign(state, Region::Barrier(self.invariant.barriers.len()));
        self.invariant.barriers.push(barrier);
    }

    /// Adds a region for `state` alone and reaches its successors.
    fn close(&mut self, state: State, cost: u64, index: &SuccessorIndex<'_>) {
        self.assign(&state, Region::Closed(self.invariant.closed.len()));
        for op in index.applicable(&state) {
            self.reach(state.apply(op), cost + u64::from(op.cost));
        }

        self.invariant.closed.push(Closed {
            state,
            cost,
            steps: Vec::new(),
            too_expensive: Vec::new(),
        });
    }

    /// Records that `region` holds `state`, which must have been reached.
    fn assign(&mut self, state: &State, region: Region) {
        self.reached[self.numbers[state]].region = Some(region);
    }

    /// Fills in the steps of the closed states, now that every state has a region.
    fn finish(mut self, index: &SuccessorIndex<'_>) -> Invariant {
        for closed in &mut self.invariant.closed {
            for op in index.applicable(&closed.state) {
                if closed.cost + u64::from(op.cost) >= self.invariant.bound {
                    closed.too_expensive.push(op.cost);
                    continue;
                }

                let number = self.numbers[&closed.state.apply(op)];
                let region = self.reached[number].region;
                closed
                    .steps
                    .push((op.id, region.expect("every reached state had its turn")));
            }
        }

        self.invariant
    }
}
