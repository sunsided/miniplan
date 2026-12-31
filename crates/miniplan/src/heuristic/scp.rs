//! Saturated cost partitioning over projections of the task ([`HScp`]).

mod patterns;

use std::cell::RefCell;

use sas_plus::{State as SasState, TaskError};

use crate::finite_domain::Encoding;
use crate::heuristic::scp::patterns::{Projected, projections};
use crate::search::successors::SuccessorIndex;
use crate::search::{HValue, Heuristic, PreparedHeuristic};
use crate::task::{State, Task};

/// How many sample states get an order of the projections of their own.
const MAX_ORDERS: usize = 30;

/// How many transitions all orders together may process. Bounds the preparation time.
const MAX_WORK: usize = 15_000_000;

/// The longest random walk to a sample state, in steps.
const MAX_WALK: u64 = 100;

/// Saturated cost partitioning over projections (Seipp, Keller & Helmert, 2020).
///
/// Looks at small parts of the task, such as one package and one truck, and computes the exact
/// cost of reaching the goal in each. Splitting the action costs among the parts keeps the sum
/// of these costs admissible. The split depends on the order of the parts, so several orders
/// are prepared, each good for one sample state, and the largest estimate counts.
///
/// Preparing takes up to a few seconds on large tasks, but an estimate is then only a few
/// table lookups. Estimates are only valid for states reachable from the initial state.
///
/// Ignores conditions and goals on derived facts that operators can change, so the estimate is
/// low on tasks that depend on them.
///
/// # Examples
///
/// ```
/// use miniplan::heuristic::HScp;
/// use miniplan::search::Heuristic;
///
/// assert_eq!(HScp.name(), "scp");
/// ```
pub struct HScp;

impl Heuristic for HScp {
    fn name(&self) -> &'static str {
        "scp"
    }

    fn estimate(&self, task: &Task, state: &State) -> HValue {
        self.prepare(task)(state)
    }

    fn prepare<'a>(&'a self, task: &'a Task) -> PreparedHeuristic<'a> {
        let encoding = Encoding::with_mutex_groups(task);
        let validity = encoding.task.validate();
        if matches!(validity, Err(TaskError::ContradictoryGoal { .. })) {
            return Box::new(|_| HValue::INFINITY);
        }

        let partitioning = Partitioning::new(task, &encoding);
        let buffer = RefCell::new(Vec::new());

        Box::new(move |state| {
            let mut ranks = buffer.borrow_mut();
            partitioning.rank(&encoding.state(state), &mut ranks);
            partitioning
                .value(&ranks)
                .map_or(HValue::INFINITY, to_hvalue)
        })
    }
}

/// `cost` as a heuristic value.
#[expect(
    clippy::cast_precision_loss,
    reason = "exact below 2^53, far above any sum of `u32` costs in a plan"
)]
fn to_hvalue(cost: u64) -> HValue {
    HValue(cost as f64)
}

/// Goal distances of each projection by abstract state, `None` for dead ends.
type Distances = Vec<Vec<Option<u64>>>;

/// Projections with one or more partitionings of the operator costs among them.
struct Partitioning {
    /// The projections the costs are divided among.
    projections: Vec<Projected>,
    /// For each order, the goal distances under the costs each projection got.
    orders: Vec<Distances>,
}

impl Partitioning {
    /// Prepares orders for the initial state and for sample states of `task`. Keeps those that
    /// improve the estimate of some sample.
    fn new(task: &Task, encoding: &Encoding) -> Self {
        let costs = encoding.task.costs();
        let projections = projections(&encoding.task);
        let transitions: usize = projections.iter().map(Projected::num_transitions).sum();
        let max_orders = (MAX_WORK / transitions.max(1)).clamp(1, MAX_ORDERS);

        let mut full_costs = Vec::with_capacity(projections.len());
        let mut wanted = Vec::with_capacity(projections.len());
        for projection in &projections {
            let distances = projection.goal_distances(&costs);
            wanted.push(projection.saturated(&distances).iter().sum::<u64>());
            full_costs.push(distances);
        }

        let mut partitioning = Self {
            projections,
            orders: Vec::new(),
        };
        let init = partitioning.ranks(&encoding.state(&task.init));
        let order = partitioning.order_for(&init, &full_costs, &wanted);
        partitioning
            .orders
            .push(partitioning.partition(&order, &costs));

        let estimate = partitioning.value(&init).unwrap_or(0);
        let samples: Vec<Vec<usize>> = sample_states(task, estimate, max_orders - 1)
            .iter()
            .map(|state| partitioning.ranks(&encoding.state(state)))
            .collect();
        for sample in &samples {
            let order = partitioning.order_for(sample, &full_costs, &wanted);
            let distances = partitioning.partition(&order, &costs);
            let improves = |ranks: &Vec<usize>| {
                partitioning.value(ranks).is_some_and(|best| {
                    sum_of(&distances, ranks).is_none_or(|estimate| estimate > best)
                })
            };
            if samples.iter().any(improves) {
                partitioning.orders.push(distances);
            }
        }

        partitioning
    }

    /// Writes the abstract state of `state` in every projection to `ranks`.
    fn rank(&self, state: &SasState, ranks: &mut Vec<usize>) {
        ranks.clear();
        ranks.extend(self.projections.iter().map(|p| p.rank(state)));
    }

    /// The abstract state of `state` in every projection.
    fn ranks(&self, state: &SasState) -> Vec<usize> {
        let mut ranks = Vec::new();
        self.rank(state, &mut ranks);
        ranks
    }

    /// The largest estimate of any order; `None` for a dead end.
    fn value(&self, ranks: &[usize]) -> Option<u64> {
        self.orders
            .iter()
            .try_fold(0, |best, order| Some(sum_of(order, ranks)?.max(best)))
    }

    /// Orders the projections for the state with the abstract states `ranks`: first those with
    /// a high goal distance in `full_costs` for the total cost they use up, in `wanted`.
    fn order_for(&self, ranks: &[usize], full_costs: &Distances, wanted: &[u64]) -> Vec<usize> {
        #[expect(clippy::cast_precision_loss, reason = "only ranks the projections")]
        let score = |i: usize| {
            let distance = full_costs[i][ranks[i]].unwrap_or(0) as f64;
            distance / (wanted[i] as f64 + 1.0)
        };
        let mut order: Vec<usize> = (0..self.projections.len()).collect();
        order.sort_by(|&a, &b| score(b).total_cmp(&score(a)));

        order
    }

    /// Gives each projection in turn the costs it needs to keep its goal distances under the
    /// remaining `costs`, and returns these distances.
    fn partition(&self, order: &[usize], costs: &[u64]) -> Distances {
        let mut remaining = costs.to_vec();
        let mut distances = vec![Vec::new(); self.projections.len()];
        for &i in order {
            let projection = &self.projections[i];
            distances[i] = projection.goal_distances(&remaining);
            projection.subtract(&projection.saturated(&distances[i]), &mut remaining);
        }

        distances
    }
}

/// The sum of the goal distances of the abstract states `ranks`; `None` if one is a dead end.
fn sum_of(distances: &Distances, ranks: &[usize]) -> Option<u64> {
    distances
        .iter()
        .zip(ranks)
        .try_fold(0, |sum, (of_state, &rank)| Some(sum + of_state[rank]?))
}

/// The ends of `count` random walks from the initial state of `task`. The walks are about
/// twice as long as a plan of cost `estimate`, and the same in every run.
fn sample_states(task: &Task, estimate: u64, count: usize) -> Vec<State> {
    let total: u64 = task.operators.iter().map(|op| u64::from(op.cost)).sum();
    let mean = (total / (task.operators.len().max(1) as u64)).max(1);
    let longest = (2 * estimate / mean).clamp(1, MAX_WALK);
    let index = SuccessorIndex::new(task);
    let mut random = Random(0x9e37_79b9_7f4a_7c15);

    (0..count)
        .map(|_| {
            let mut state = task.init.clone();
            for _ in 0..=random.below(longest) {
                let applicable: Vec<_> = index.applicable(&state).collect();
                if applicable.is_empty() {
                    break;
                }
                let choice = random.below(applicable.len() as u64);
                state = task.successor(&state, applicable[usize::try_from(choice).unwrap_or(0)]);
            }
            state
        })
        .collect()
}

/// A small xorshift generator. Good enough for sampling; its state is never zero.
struct Random(u64);

impl Random {
    /// The next number below `bound`, which is at least 1.
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;

        self.0 % bound
    }
}

#[cfg(test)]
mod tests {
    use rustc_hash::FxHashMap;

    use super::*;
    use crate::ground::ground;
    use crate::pddl_io::load_combined_str;

    /// The cost of the cheapest plan from every state reachable in `task`, infinite without
    /// one.
    fn exact_costs(task: &Task) -> Vec<(State, f64)> {
        let mut states = vec![task.init.clone()];
        let mut index_of = FxHashMap::from_iter([(task.init.clone(), 0)]);
        let mut steps = Vec::new();
        let mut next = 0;
        while next < states.len() {
            let state = states[next].clone();
            for op in task.operators.iter().filter(|op| state.applicable(op)) {
                let successor = state.apply(op);
                let target = *index_of.entry(successor.clone()).or_insert(states.len());
                if target == states.len() {
                    states.push(successor);
                }
                steps.push((next, target, f64::from(op.cost)));
            }
            next += 1;
        }

        let is_goal = |state: &State| state.satisfies(&task.goal_pos, &task.goal_neg);
        let start = |state| if is_goal(state) { 0.0 } else { f64::INFINITY };
        let mut costs: Vec<f64> = states.iter().map(start).collect();
        for _ in 0..states.len() {
            for &(from, to, cost) in &steps {
                costs[from] = costs[from].min(cost + costs[to]);
            }
        }

        states.into_iter().zip(costs).collect()
    }

    /// With conditional effects whose conditions lie outside a projection, no estimate exceeds
    /// the real cost. Turning dial `?d` moves the two pointers that are set to it.
    #[test]
    fn admissible_with_conditional_effects() {
        let (domain, problem) = load_combined_str(
            "(define (domain d) (:requirements :adl :action-costs)
               (:predicates (at ?p ?x) (next ?x ?y) (set ?p ?d) (pointer ?p) (dial ?d))
               (:functions (total-cost))
               (:action turn :parameters (?d) :precondition (dial ?d)
                 :effect (and (increase (total-cost) 3)
                   (forall (?p ?x ?y) (when (and (set ?p ?d) (at ?p ?x) (next ?x ?y))
                     (and (not (at ?p ?x)) (at ?p ?y))))))
               (:action switch :parameters (?p ?d ?e)
                 :precondition (and (set ?p ?d) (dial ?e) (not (= ?d ?e)))
                 :effect (and (not (set ?p ?d)) (set ?p ?e) (increase (total-cost) 1))))
             (define (problem p) (:domain d) (:objects p q x y z d e)
               (:init (pointer p) (pointer q) (dial d) (dial e) (set p d) (set q d)
                 (at p x) (at q x) (next x y) (next y z) (next z x) (= (total-cost) 0))
               (:goal (and (at p y) (at q z))) (:metric minimize (total-cost)))",
        )
        .expect("source parses");
        let task = ground(&domain, &problem).expect("grounds");
        let estimate = HScp.prepare(&task);

        assert!(estimate(&task.init).0 > 0.0);
        let exact = exact_costs(&task);
        assert_eq!(exact.len(), 36);
        for (state, cost) in exact {
            let estimated = estimate(&state).0;
            assert!(estimated <= cost, "{estimated} > {cost} in {state:?}");
        }
    }
}
