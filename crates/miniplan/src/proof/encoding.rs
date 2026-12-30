//! The formula of a [`BoundProof`](super::BoundProof): the task, the invariant and the claim.

use std::collections::BTreeSet;
use std::fmt::Write;

use crate::proof::invariant::{Barrier, Invariant, Region};
use crate::proof::writer::{
    CostDigits, GOAL_FAILS, INIT_FAILS, ONE_OPERATOR, SOME_OPERATOR, STEP_FAILS, Term, Time, all,
    at_least, define, define_all, frame, not, operator_label, signed, step_cost, units,
};
use crate::task::{CondEffect, Operator, State, Task};

/// The unconditional effect of an operator, or one of its conditional effects.
pub(super) struct Effect<'t> {
    /// The operator.
    pub(super) op: &'t Operator,
    /// The conditional effect. `None` for the unconditional one.
    conditional: Option<(usize, &'t CondEffect)>,
}

impl<'t> Effect<'t> {
    /// All effects of `op`, the unconditional one first.
    pub(super) fn of(op: &'t Operator) -> impl Iterator<Item = Self> {
        let conditional = op.conditional.iter().enumerate();
        std::iter::once(None)
            .chain(conditional.map(Some))
            .map(move |conditional| Self { op, conditional })
    }

    /// The variable for "the step has this effect".
    pub(super) fn variable(&self) -> String {
        match self.conditional {
            None => format!("t{}", self.op.id.0),
            Some((number, _)) => format!("u{}_{number}", self.op.id.0),
        }
    }

    /// Whether it depends on a condition of its own.
    pub(super) fn is_conditional(&self) -> bool {
        self.conditional.is_some()
    }

    /// The facts it adds.
    pub(super) fn adds(&self) -> &'t State {
        self.conditional.map_or(&self.op.add, |(_, e)| &e.add)
    }

    /// The facts it deletes, unless another effect of the operator adds them.
    pub(super) fn deletes(&self) -> &'t State {
        self.conditional.map_or(&self.op.del, |(_, e)| &e.del)
    }

    /// The facts that must hold before the step.
    pub(super) fn positive_conditions(&self) -> impl Iterator<Item = usize> {
        let extra = self.conditional.map(|(_, effect)| &effect.cond_pos);
        let extra = extra.into_iter().flat_map(|facts| facts.0.ones());
        self.op.pre_pos.0.ones().chain(extra)
    }
}

/// The formula for `invariant`, which belongs to `task`. Also returns the number of
/// constraints for each operator, which [`operator_label`] numbers.
pub(super) fn formula(task: &Task, invariant: &Invariant) -> (String, Vec<usize>) {
    let digits = CostDigits::below(invariant.bound);
    let mut out = String::new();

    writeln!(out, "* Every plan costs at least {}.", invariant.bound)
        .expect("a string takes all text");
    out.push_str("* section: task\n");
    cost_constraints(&mut out, invariant.bound, digits);
    let counts = task.operators.iter().map(|op| {
        let mut constraints = OperatorConstraints {
            out: &mut out,
            op,
            count: 0,
        };
        constraints.write();

        constraints.count
    });
    let counts = counts.collect();

    step_cost_constraints(&mut out, task, digits);
    frame_constraints(&mut out, task);

    let parts = InvariantParts::new(invariant);
    for (time, title) in Time::BOTH.into_iter().zip(["before", "after"]) {
        writeln!(out, "* section: invariant {title}").expect("a string takes all text");
        parts.definitions(&mut out, task.num_facts(), digits, time);
    }

    out.push_str("* section: claim\n");
    claim_constraints(&mut out, task, digits);

    (out, counts)
}

/// Limits the cost to less than `bound` before and after the step, and says that it never
/// falls.
fn cost_constraints(out: &mut String, bound: u64, digits: CostDigits) {
    for (time, label) in Time::BOTH.into_iter().zip(["@max", "@max^"]) {
        let slack = (digits.max() + 1).saturating_sub(u128::from(bound));
        let degree = if bound == 0 { 1 } else { slack };
        out.push_str(label);
        out.push(' ');
        at_least(out, digits.terms(time, true), degree);
    }

    out.push_str("@w0 ");
    at_least(out, cost_difference(digits), digits.max());
}

/// Terms that sum up to [`CostDigits::max`] plus the cost of the step.
fn cost_difference(digits: CostDigits) -> impl Iterator<Item = Term> {
    let after = digits.terms(Time::After, false);
    after.chain(digits.terms(Time::Before, true))
}

/// Writes what it means that the step is a certain operator.
struct OperatorConstraints<'a> {
    /// The formula so far.
    out: &'a mut String,
    /// The operator.
    op: &'a Operator,
    /// The number of its constraints so far.
    count: usize,
}

impl OperatorConstraints<'_> {
    /// Writes the precondition, the cost and the effects.
    fn write(&mut self) {
        let op = self.op;
        for effect in Effect::of(op) {
            let variable = effect.variable();
            if let Some((_, conditional)) = effect.conditional {
                let conditions =
                    literals(&conditional.cond_pos, &conditional.cond_neg, Time::Before);
                let step = format!("t{}", op.id.0);
                define_all(self.out, &variable, [step].into_iter().chain(conditions));
            } else {
                let conditions = literals(&op.pre_pos, &op.pre_neg, Time::Before);
                self.implies(&variable, conditions.chain([step_cost(op.cost)]));
            }

            self.effect(&effect);
        }
    }

    /// Starts the next constraint.
    fn label(&mut self) {
        let label = operator_label(self.op.id.0, self.count);
        write!(self.out, "{label} ").expect("a string takes all text");
        self.count += 1;
    }

    /// Writes "`variable` implies all of `literals`".
    fn implies(&mut self, variable: &str, literals: impl IntoIterator<Item = String>) {
        self.label();
        implies(self.out, variable, literals);
    }

    /// Says that `effect` makes its adds true, and its deletes false unless another effect of
    /// the operator adds them.
    fn effect(&mut self, effect: &Effect<'_>) {
        let variable = effect.variable();
        let adds = effect.adds().0.ones().map(|fact| Time::After.fact(fact));
        let mut certain: Vec<String> = adds.collect();

        for fact in effect.deletes().0.ones() {
            let adders: Vec<String> = Effect::of(self.op)
                .filter(|other| other.adds().0.contains(fact))
                .map(|other| other.variable())
                .collect();
            let deleted = not(&Time::After.fact(fact));
            if adders.is_empty() {
                certain.push(deleted);
            } else if !adders.contains(&variable) {
                self.label();
                let clause = [not(&variable), deleted].into_iter().chain(adders);
                at_least(self.out, units(clause), 1);
            }
        }

        if !certain.is_empty() {
            self.implies(&variable, certain);
        }
    }
}

/// The literals for "all of `positive` and none of `negative` hold" at `time`.
fn literals(positive: &State, negative: &State, time: Time) -> impl Iterator<Item = String> {
    let positive = positive.0.ones().map(move |fact| time.fact(fact));
    positive.chain(negative.0.ones().map(move |fact| not(&time.fact(fact))))
}

/// Appends "`variable` implies all of `literals`" to `out`.
fn implies(out: &mut String, variable: &str, literals: impl IntoIterator<Item = String>) {
    write!(out, "{variable} ==> ").expect("a string takes all text");
    all(out, literals);
}

/// Says that the cost grows by the cost of the step, and that the step is one operator at
/// most.
fn step_cost_constraints(out: &mut String, task: &Task, digits: CostDigits) {
    let costs: BTreeSet<u32> = task.operators.iter().map(|op| op.cost).collect();
    for cost in costs.into_iter().filter(|&cost| cost > 0) {
        let variable = step_cost(cost);
        write!(out, "@{variable} {variable} ==> ").expect("a string takes all text");
        at_least(
            out,
            cost_difference(digits),
            digits.max() + u128::from(cost),
        );
    }

    if let Some(others) = task.operators.len().checked_sub(1) {
        write!(out, "{ONE_OPERATOR} ").expect("a string takes all text");
        let not_taken = operator_variables(task).map(|variable| not(&variable));
        at_least(out, units(not_taken), others as u128);
    }
}

/// The variables for "the step is this operator".
fn operator_variables(task: &Task) -> impl Iterator<Item = String> + '_ {
    task.operators.iter().map(|op| format!("t{}", op.id.0))
}

/// Says that a fact only changes through an effect that adds or deletes it.
fn frame_constraints(out: &mut String, task: &Task) {
    let mut adders = vec![Vec::new(); task.num_facts()];
    let mut deleters = vec![Vec::new(); task.num_facts()];
    for effect in task.operators.iter().flat_map(Effect::of) {
        for fact in effect.adds().0.ones() {
            adders[fact].push(effect.variable());
        }

        for fact in effect.deletes().0.ones() {
            deleters[fact].push(effect.variable());
        }
    }

    for (fact, (adders, deleters)) in adders.into_iter().zip(deleters).enumerate() {
        let (before, after) = (Time::Before.fact(fact), Time::After.fact(fact));
        write!(out, "{} ", frame(fact, true)).expect("a string takes all text");
        let added = [before.clone(), not(&after)].into_iter().chain(adders);
        at_least(out, units(added), 1);
        write!(out, "{} ", frame(fact, false)).expect("a string takes all text");
        let deleted = [not(&before), after].into_iter().chain(deleters);
        at_least(out, units(deleted), 1);
    }
}

/// The conditions that the regions of an invariant share, so that each gets one variable.
struct InvariantParts<'i> {
    /// The invariant.
    invariant: &'i Invariant,
    /// The costs that regions compare with, all between zero and the bound.
    costs: BTreeSet<u64>,
    /// The sizes of the closed states.
    sizes: BTreeSet<usize>,
    /// Facts with a barrier level below the bound.
    affordable: BTreeSet<(usize, u64)>,
}

impl<'i> InvariantParts<'i> {
    /// Collects the shared conditions of `invariant`.
    fn new(invariant: &'i Invariant) -> Self {
        let bound = invariant.bound;
        let raised = invariant.barriers.iter().flat_map(Barrier::raised);
        let affordable: BTreeSet<_> = raised.filter(|&(_, level)| level < bound).collect();
        let levels = affordable.iter().map(|&(_, level)| level);
        let bases = invariant.barriers.iter().map(|b| b.base);
        let closed = &invariant.closed;

        Self {
            invariant,
            costs: closed
                .iter()
                .map(|c| c.cost)
                .chain(bases)
                .chain(levels)
                .filter(|&cost| cost > 0)
                .collect(),
            sizes: closed.iter().map(|c| c.state.0.count_ones(..)).collect(),
            affordable,
        }
    }

    /// Defines the invariant at `time`. The text for both times is the same but for the
    /// endings of the names.
    fn definitions(&self, out: &mut String, num_facts: usize, digits: CostDigits, time: Time) {
        for &cost in &self.costs {
            let digits = digits.terms(time, false);
            define(out, &time.cost_at_least(cost), digits, u128::from(cost));
        }

        for &size in &self.sizes {
            let absent = (0..num_facts).map(|fact| not(&time.fact(fact)));
            let degree = (num_facts - size) as u128;
            define(out, &time.at_most(size), units(absent), degree);
        }

        for &(fact, level) in &self.affordable {
            let options = [not(&time.fact(fact)), time.cost_at_least(level)];
            define(out, &time.affordable(fact, level), units(options), 1);
        }

        let mut regions = Vec::new();
        for (number, closed) in self.invariant.closed.iter().enumerate() {
            regions.push(time.closed(number));
            let facts = closed.state.0.ones().map(|fact| time.fact(fact));
            let size = time.at_most(closed.state.0.count_ones(..));
            let parts = [size].into_iter().chain(at_cost(closed.cost, time));
            define_all(out, &time.closed(number), parts.chain(facts));
        }

        for (number, barrier) in self.invariant.barriers.iter().enumerate() {
            regions.push(time.barrier(number));
            let facts = barrier
                .raised()
                .map(|(fact, level)| affordable(fact, level, self.invariant.bound, time));
            let parts = at_cost(barrier.base, time).into_iter().chain(facts);
            define_all(out, &time.barrier(number), parts);
        }

        define(out, &time.invariant(), units(regions), 1);
    }
}

/// The literal for "the cost is at least `cost`" at `time`. `None` if that is always so.
pub(super) fn at_cost(cost: u64, time: Time) -> Option<String> {
    (cost > 0).then(|| time.cost_at_least(cost))
}

/// The literal for "`fact` holds only at the cost `level` or above" at `time`.
pub(super) fn affordable(fact: usize, level: u64, bound: u64, time: Time) -> String {
    if level < bound {
        time.affordable(fact, level)
    } else {
        not(&time.fact(fact))
    }
}

/// The variable for membership in `region` at `time`.
pub(super) fn region_variable(region: Region, time: Time) -> String {
    match region {
        Region::Closed(number) => time.closed(number),
        Region::Barrier(number) => time.barrier(number),
    }
}

/// Says that the invariant is violated: by the initial state, by a goal state or by a step.
fn claim_constraints(out: &mut String, task: &Task, digits: CostDigits) {
    let (before, after) = (Time::Before.invariant(), Time::After.invariant());

    let init = (0..task.num_facts())
        .map(|fact| signed(&Time::Before.fact(fact), task.init.0.contains(fact)));
    let free = digits.terms(Time::Before, true).map(|(_, digit)| digit);
    implies(out, INIT_FAILS, init.chain(free).chain([not(&before)]));

    let goal = literals(&task.goal_pos, &task.goal_neg, Time::Before);
    write!(out, "@{GOAL_FAILS} ").expect("a string takes all text");
    implies(out, GOAL_FAILS, goal.chain([before.clone()]));

    implies(out, STEP_FAILS, [before, not(&after)]);
    write!(out, "{SOME_OPERATOR} {STEP_FAILS} ==> ").expect("a string takes all text");
    at_least(out, units(operator_variables(task)), 1);

    let failures = [INIT_FAILS, GOAL_FAILS, STEP_FAILS].map(str::to_owned);
    at_least(out, units(failures), 1);
}
