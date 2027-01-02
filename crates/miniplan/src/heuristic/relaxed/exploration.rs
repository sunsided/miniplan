//! The forward relaxed exploration: the cheapest relaxed cost of every fact from one state.
//!
//! [`RelaxedTask`] holds what does not depend on the state, so one search builds it once and
//! explores from many states. [`RelaxedTask::explore`] works like Dijkstra's algorithm. It
//! settles facts in the order of their cost, and an effect fires when its last condition
//! settles. Each effect fires at most once, so facts that stay out of reach cost no work.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use pddl::BinaryComparison;

use crate::numeric::{Change, Comparison};
use crate::task::{Operator, State, Task};

/// Outcome of the forward relaxed exploration from one state.
pub(super) struct RpgResult {
    /// Relaxed cost per fact index: `0.0` for facts of the start state,
    /// `f64::INFINITY` for facts the relaxation cannot reach.
    pub(super) fact_cost: Vec<f64>,
    /// What set each fact's cost; `None` for start facts and unreachable facts.
    pub(super) achiever: Vec<Option<Achiever>>,
    /// How often the achiever has to be applied; above 1 only for comparisons.
    pub(super) repetitions: Vec<f64>,
}

/// What reaches a fact most cheaply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Achiever {
    /// An effect of an operator.
    Operator {
        /// Index into `task.operators`.
        op: usize,
        /// Index into the operator's conditional effects. `None` if the operator
        /// adds the fact unconditionally.
        conditional: Option<usize>,
    },
    /// An axiom, as index into `task.axioms`.
    Axiom(usize),
}

/// How the relaxed exploration combines the costs of an operator's preconditions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Aggregate {
    /// Sum of the precondition costs (h^add, h^FF).
    Sum,
    /// Largest precondition cost (h^max). Gives admissible, consistent per-fact costs.
    Max,
}

impl Aggregate {
    /// The combined cost of a set of facts and one more fact.
    fn combine(self, combined: f64, fact_cost: f64) -> f64 {
        match self {
            Self::Sum => combined + fact_cost,
            Self::Max => combined.max(fact_cost),
        }
    }
}

/// The delete relaxation of a task: its add effects, indexed by the facts they need.
///
/// Axioms count as effects that cost nothing. An operator that brings the sides of a comparison
/// closer adds its fact, at the cost of one application for [`Aggregate::Max`] and of as many as
/// it takes for [`Aggregate::Sum`]. Deletes and negative conditions are left out. A relaxed state never loses a fact, so it
/// cannot tell whether a fact could have been deleted again.
pub(super) struct RelaxedTask<'t> {
    /// The task this relaxes.
    pub(super) task: &'t Task,
    /// One entry per operator and one per conditional effect, in operator order, then one per
    /// axiom.
    effects: Vec<RelaxedEffect>,
    /// Per fact index, the indices of the effects that need the fact. An effect is listed
    /// twice if both the precondition and the effect condition name the fact, because
    /// [`Aggregate::Sum`] counts it twice.
    needed_by: Vec<Vec<usize>>,
}

/// The adds of an operator, of one of its conditional effects, or of an axiom.
struct RelaxedEffect {
    /// Identifies the effect in the task.
    achiever: Achiever,
    /// Cost of the operator, 0 for an axiom.
    cost: f64,
    /// Number of facts the effect needs, repeated ones included.
    num_conditions: usize,
    /// Indices of the facts it adds.
    adds: Vec<usize>,
    /// The comparisons it can make true, as indices into `task.comparisons`, with the change
    /// of their difference.
    compares: Vec<(usize, Change)>,
}

impl<'t> RelaxedTask<'t> {
    /// Builds the relaxation of `task`. This takes about as long as one exploration.
    pub(super) fn new(task: &'t Task) -> Self {
        let mut relaxed = Self {
            task,
            effects: Vec::new(),
            needed_by: vec![Vec::new(); task.num_facts()],
        };

        for (op_idx, op) in task.operators.iter().enumerate() {
            let cost = f64::from(op.cost);
            let achiever = |conditional| Achiever::Operator {
                op: op_idx,
                conditional,
            };
            relaxed.push_effect(achiever(None), cost, op.pre_pos.0.ones(), op.add.0.ones());
            relaxed.effects.last_mut().expect("just pushed").compares = compares(task, op);

            for (cond_idx, cond) in op.conditional.iter().enumerate() {
                let conditions = op.pre_pos.0.ones().chain(cond.cond_pos.0.ones());
                relaxed.push_effect(
                    achiever(Some(cond_idx)),
                    cost,
                    conditions,
                    cond.add.0.ones(),
                );
            }
        }

        for (index, axiom) in task.axioms.iter().enumerate() {
            let achiever = Achiever::Axiom(index);
            relaxed.push_effect(achiever, 0.0, axiom.pos.0.ones(), [axiom.head.0]);
        }

        relaxed
    }

    /// Appends one effect and files it under each fact in `conditions`.
    ///
    /// A condition outside the task's facts counts but is not filed, so the effect never
    /// fires.
    fn push_effect(
        &mut self,
        achiever: Achiever,
        cost: f64,
        conditions: impl Iterator<Item = usize>,
        adds: impl IntoIterator<Item = usize>,
    ) {
        let index = self.effects.len();
        let mut num_conditions = 0;
        for fact in conditions {
            num_conditions += 1;
            if let Some(effects) = self.needed_by.get_mut(fact) {
                effects.push(index);
            }
        }

        self.effects.push(RelaxedEffect {
            achiever,
            cost,
            num_conditions,
            adds: adds.into_iter().collect(),
            compares: Vec::new(),
        });
    }

    /// The relaxed cost and achiever of every fact, starting from `state`.
    ///
    /// Operator costs are never negative, so a fact's cost is final once it leaves the
    /// queue. Among equally cheap achievers, the one that fires first wins.
    pub(super) fn explore(&self, state: &State, aggregate: Aggregate) -> RpgResult {
        let mut exploration = Exploration::new(self, aggregate, state);
        for fact in state.0.ones() {
            exploration.reach(fact, 0.0, None);
        }

        for (index, effect) in self.effects.iter().enumerate() {
            if effect.num_conditions == 0 {
                exploration.fire(index);
            }
        }

        while let Some((fact, cost)) = exploration.next_settled() {
            for &index in &self.needed_by[fact] {
                exploration.meet_condition(index, cost);
            }
        }

        exploration.result
    }
}

/// The comparisons of `task` that `op` can make true, with the change of their difference.
///
/// A comparison whose sides it does not change or moves the wrong way is left out. For `=`,
/// both ways count, as another operator can overshoot.
fn compares(task: &Task, op: &Operator) -> Vec<(usize, Change)> {
    let helps = |comparison: &Comparison, change| {
        let Change::By(by) = change else {
            return true;
        };
        match comparison.operator {
            BinaryComparison::Equal => by != 0.0,
            BinaryComparison::GreaterThan | BinaryComparison::GreaterOrEqual => by > 0.0,
            BinaryComparison::LessThan | BinaryComparison::LessThanOrEqual => by < 0.0,
        }
    };

    if op.numeric.is_empty() {
        return Vec::new();
    }

    let comparisons = task.comparisons.iter().enumerate();
    comparisons
        .map(|(index, comparison)| (index, comparison, comparison.change(&op.numeric)))
        .filter(|(_, comparison, change)| helps(comparison, *change))
        .map(|(index, _, change)| (index, change))
        .collect()
}

/// How far one effect is from firing.
struct Progress {
    /// Conditions that are not settled yet.
    unmet: usize,
    /// The [`Aggregate`] of the settled conditions' costs.
    cost: f64,
}

/// The state of one [`RelaxedTask::explore`] run.
struct Exploration<'r> {
    /// The effects that can fire.
    effects: &'r [RelaxedEffect],
    /// The comparisons of the task.
    comparisons: &'r [Comparison],
    /// The values of the start state.
    values: &'r [f64],
    /// How condition costs are combined.
    aggregate: Aggregate,
    /// Progress of each effect, by effect index.
    progress: Vec<Progress>,
    /// Reached facts as `(cost, fact)`, cheapest first. A fact has an outdated entry for each
    /// higher cost it had before. Costs are stored as bits, which order like the values
    /// because no cost is negative or NaN: each one is a sum or maximum of `0.0` and `u32`
    /// operator costs. A sum that overflows is infinite, and [`Exploration::reach`] does not
    /// queue it.
    queue: BinaryHeap<Reverse<(u64, usize)>>,
    /// Costs and achievers so far.
    result: RpgResult,
}

impl<'r> Exploration<'r> {
    /// An exploration that has reached no fact yet.
    fn new(relaxed: &'r RelaxedTask<'_>, aggregate: Aggregate, state: &'r State) -> Self {
        let num_facts = relaxed.needed_by.len();
        let progress = relaxed
            .effects
            .iter()
            .map(|effect| Progress {
                unmet: effect.num_conditions,
                cost: 0.0,
            })
            .collect();

        Self {
            effects: &relaxed.effects,
            comparisons: &relaxed.task.comparisons,
            values: state.values(),
            aggregate,
            progress,
            queue: BinaryHeap::new(),
            result: RpgResult {
                fact_cost: vec![f64::INFINITY; num_facts],
                achiever: vec![None; num_facts],
                repetitions: vec![1.0; num_facts],
            },
        }
    }

    /// Records that `achiever` reaches `fact` at `cost`, if that is cheaper than before.
    fn reach(&mut self, fact: usize, cost: f64, achiever: Option<Achiever>) {
        if cost < self.result.fact_cost[fact] {
            self.result.fact_cost[fact] = cost;
            self.result.achiever[fact] = achiever;
            self.queue.push(Reverse((cost.to_bits(), fact)));
        }
    }

    /// The next fact whose cost is final, with that cost. `None` once every reachable fact is
    /// settled.
    fn next_settled(&mut self) -> Option<(usize, f64)> {
        while let Some(Reverse((bits, fact))) = self.queue.pop() {
            let cost = self.result.fact_cost[fact];
            if cost.to_bits() == bits {
                return Some((fact, cost));
            }
        }

        None
    }

    /// Counts one condition of effect `index` as settled at `cost`, and fires the effect if
    /// it was the last one.
    fn meet_condition(&mut self, index: usize, cost: f64) {
        let progress = &mut self.progress[index];
        progress.unmet -= 1;
        progress.cost = self.aggregate.combine(progress.cost, cost);

        if progress.unmet == 0 {
            self.fire(index);
        }
    }

    /// Reaches every fact that the effect adds and every comparison it can make true. All its conditions must be settled.
    fn fire(&mut self, effect_index: usize) {
        let effects = self.effects;
        let effect = &effects[effect_index];
        let cost = effect.cost + self.progress[effect_index].cost;
        for &fact in &effect.adds {
            self.reach(fact, cost, Some(effect.achiever));
        }

        for &(index, change) in &effect.compares {
            let comparison = &self.comparisons[index];
            let times = self.repetitions(comparison, change);
            let cost = times * effect.cost + self.progress[effect_index].cost;
            if cost < self.result.fact_cost[comparison.fact.0] {
                self.result.repetitions[comparison.fact.0] = times;
                self.reach(comparison.fact.0, cost, Some(effect.achiever));
            }
        }
    }

    /// How many applications of an operator with `change` to count for `comparison`.
    fn repetitions(&self, comparison: &Comparison, change: Change) -> f64 {
        let Change::By(change) = change else {
            return 1.0;
        };
        let times = (comparison.difference(self.values) / change).abs().ceil();
        if self.aggregate == Aggregate::Sum && times.is_finite() {
            times.max(1.0)
        } else {
            1.0
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::collection::{btree_set, vec};
    use proptest::prelude::*;
    use rustc_hash::FxHashMap;

    use super::*;
    use crate::task::{CondEffect, Fact, FactId, OpId, TaskMeta, TypeHierarchy};

    /// Number of facts in the generated tasks.
    const FACTS: usize = 8;

    /// Strategy for a state over [`FACTS`] facts with at most `max` of them true.
    fn facts(max: usize) -> impl Strategy<Value = State> {
        btree_set(0..FACTS, 0..=max).prop_map(|facts| {
            let mut state = State::new(FACTS);
            for fact in facts {
                state.set(FactId(fact), true);
            }

            state
        })
    }

    /// Strategy for an operator with up to two conditional effects and a cost from 0 to 4.
    fn operator() -> impl Strategy<Value = Operator> {
        let effect = (facts(2), facts(2)).prop_map(|(cond_pos, add)| CondEffect {
            cond_pos,
            cond_neg: State::new(FACTS),
            add,
            del: State::new(FACTS),
        });

        (facts(3), facts(2), vec(effect, 0..=2), 0..5u32).prop_map(
            |(pre_pos, add, conditional, cost)| Operator {
                id: OpId(0),
                name: "op".into(),
                pre_pos,
                pre_neg: State::new(FACTS),
                add,
                del: State::new(FACTS),
                conditional,
                numeric: vec![],
                cost,
            },
        )
    }

    /// A task over [`FACTS`] facts with `operators`. Its initial state and goal are empty.
    fn task(operators: Vec<Operator>) -> Task {
        let facts = (0..FACTS).map(|i| Fact {
            predicate: format!("f{i}"),
            args: vec![],
        });

        Task {
            facts: facts.collect(),
            fact_index: FxHashMap::default(),
            operators,
            axioms: vec![],
            fluents: vec![],
            comparisons: vec![],
            metric: crate::task::Metric::default(),
            init: State::new(FACTS),
            goal_pos: State::new(FACTS),
            goal_neg: State::new(FACTS),
            objects: vec![],
            types: TypeHierarchy::new(),
            metadata: TaskMeta {
                domain_name: "test".into(),
                problem_name: "test".into(),
                requirements: vec![],
            },
        }
    }

    /// The combined cost of `facts` under `costs`.
    fn combined(facts: &State, costs: &[f64], aggregate: Aggregate) -> f64 {
        let costs = facts.0.ones().map(|fact| costs[fact]);
        costs.fold(0.0, |sum, cost| aggregate.combine(sum, cost))
    }

    /// The cost at which `achiever` adds its facts under `costs`.
    fn achiever_cost(task: &Task, achiever: Achiever, costs: &[f64], aggregate: Aggregate) -> f64 {
        let Achiever::Operator { op, conditional } = achiever else {
            panic!("the task has no axioms");
        };
        let op = &task.operators[op];
        let mut cost = combined(&op.pre_pos, costs, aggregate);
        if let Some(cond_idx) = conditional {
            let condition = &op.conditional[cond_idx].cond_pos;
            cost = aggregate.combine(cost, combined(condition, costs, aggregate));
        }

        cost + f64::from(op.cost)
    }

    /// Relaxed fact costs from sweeps over all effects until no cost drops: the oracle.
    fn swept_costs(task: &Task, state: &State, aggregate: Aggregate) -> Vec<f64> {
        let mut costs = vec![f64::INFINITY; FACTS];
        for fact in state.0.ones() {
            costs[fact] = 0.0;
        }

        loop {
            let before = costs.clone();
            for (op, operator) in task.operators.iter().enumerate() {
                let conditional = operator.conditional.iter().enumerate();
                let effects = std::iter::once((None, &operator.add))
                    .chain(conditional.map(|(i, effect)| (Some(i), &effect.add)));
                for (conditional, add) in effects {
                    let achiever = Achiever::Operator { op, conditional };
                    let cost = achiever_cost(task, achiever, &costs, aggregate);
                    for fact in add.0.ones() {
                        costs[fact] = costs[fact].min(cost);
                    }
                }
            }

            if costs == before {
                return costs;
            }
        }
    }

    proptest! {
        /// The exploration finds the costs that plain sweeps find, and each achiever adds
        /// its fact at exactly the recorded cost. One [`RelaxedTask`] serves both states.
        #[test]
        fn exploration_matches_sweeps(
            operators in vec(operator(), 0..12),
            states in (facts(3), facts(FACTS)),
        ) {
            let task = task(operators);
            let relaxed = RelaxedTask::new(&task);

            for state in [states.0, states.1] {
                for aggregate in [Aggregate::Sum, Aggregate::Max] {
                    let result = relaxed.explore(&state, aggregate);
                    let costs = &result.fact_cost;
                    prop_assert_eq!(costs, &swept_costs(&task, &state, aggregate));

                    for (fact, achiever) in result.achiever.iter().enumerate() {
                        let achieved = costs[fact].is_finite() && !state.contains(FactId(fact));
                        prop_assert_eq!(achiever.is_some(), achieved);
                        if let Some(achiever) = *achiever {
                            let cost = achiever_cost(&task, achiever, costs, aggregate);
                            prop_assert_eq!(cost.to_bits(), costs[fact].to_bits());
                        }
                    }
                }
            }
        }
    }
}
