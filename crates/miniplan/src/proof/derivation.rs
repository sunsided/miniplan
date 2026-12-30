//! The derivation of a [`BoundProof`](super::BoundProof): why the invariant holds.
//!
//! Adding constraints takes care of the arithmetic on costs. Everything else is unit
//! propagation (`rup`), prepared by lemmas that leave no case to split on. Each step names the
//! constraints it needs. Without these hints, the checker would propagate through the
//! definitions of all regions every time.

use std::collections::BTreeSet;
use std::fmt::Write;

use fixedbitset::FixedBitSet;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::error::MiniplanError;
use crate::limits::SetupLimits;
use crate::proof::encoding::{Effect, affordable, at_cost, region_variable};
use crate::proof::invariant::{Barrier, Closed, Invariant, Region};
use crate::proof::writer::{
    CostDigits, GOAL_FAILS, INIT_FAILS, ONE_OPERATOR, SOME_OPERATOR, STEP_FAILS, Time, at_least,
    frame, if_, not, only_if, operator_label, units,
};
use crate::task::{Operator, State, Task};

/// Derives a contradiction from the formula for `invariant`, which belongs to `task`.
/// `constraint_counts` holds the number of constraints per operator in the formula.
///
/// # Errors
///
/// Returns the error of [`SetupLimits::check`].
pub(super) fn derivation(
    task: &Task,
    invariant: &Invariant,
    constraint_counts: &[usize],
    limits: &SetupLimits,
) -> Result<String, MiniplanError> {
    let mut derivation = Derivation::new(task, invariant, constraint_counts);
    derivation
        .out
        .push_str("pseudo-Boolean proof version 3.0\n");

    for (number, barrier) in invariant.barriers.iter().enumerate() {
        limits.check()?;
        derivation.barrier(number, barrier);
    }

    for (number, closed) in invariant.closed.iter().enumerate() {
        limits.check()?;
        derivation.closed(number, closed);
    }

    let out = &mut derivation.out;
    for failure in [INIT_FAILS, GOAL_FAILS, STEP_FAILS] {
        writeln!(out, "rup 1 ~{failure} >= 1 ;").expect("a string takes all text");
    }

    out.push_str("rup >= 1 ;\noutput NONE ;\nconclusion UNSAT ;\n");
    out.push_str("end pseudo-Boolean proof ;\n");

    Ok(derivation.out)
}

/// The key of an effect lemma: the index of the effect, the condition with the largest level
/// and that level, and the cost after the step.
type EffectLemma = (usize, Option<usize>, u64, u64);

/// A derivation in progress.
struct Derivation<'t> {
    /// The task.
    task: &'t Task,
    /// The invariant to prove.
    invariant: &'t Invariant,
    /// The number of constraints per operator in the formula.
    constraint_counts: &'t [usize],
    /// All effects of the task.
    effects: Vec<Effect<'t>>,
    /// Per fact index, the indices of the effects that add the fact.
    adders: Vec<Vec<usize>>,
    /// Per fact index, the indices of the effects that delete the fact.
    deleters: Vec<Vec<usize>>,
    /// The digits of the cost.
    digits: CostDigits,
    /// The cost lemmas so far; see [`Derivation::cost_lemma`].
    cost_lemmas: FxHashSet<(u64, u32, u64)>,
    /// The labels of the effect lemmas so far.
    effect_lemmas: FxHashMap<EffectLemma, String>,
    /// The text so far.
    out: String,
}

impl<'t> Derivation<'t> {
    /// An empty derivation.
    fn new(task: &'t Task, invariant: &'t Invariant, constraint_counts: &'t [usize]) -> Self {
        let effects: Vec<_> = task.operators.iter().flat_map(Effect::of).collect();
        let effects_on = |facts: fn(&Effect<'t>) -> &'t State| {
            let mut by_fact = vec![Vec::new(); task.num_facts()];
            for (index, effect) in effects.iter().enumerate() {
                for fact in facts(effect).0.ones() {
                    by_fact[fact].push(index);
                }
            }

            by_fact
        };

        Self {
            task,
            invariant,
            constraint_counts,
            adders: effects_on(Effect::adds),
            deleters: effects_on(Effect::deletes),
            effects,
            digits: CostDigits::below(invariant.bound),
            cost_lemmas: FxHashSet::default(),
            effect_lemmas: FxHashMap::default(),
            out: String::new(),
        }
    }

    /// Adds "one of `literals` is true" by unit propagation through the constraints `hints`,
    /// and labels it with `label`.
    fn clause(
        &mut self,
        label: &str,
        literals: impl IntoIterator<Item = String>,
        hints: impl IntoIterator<Item = String>,
    ) {
        write!(self.out, "{label} rup ").expect("a string takes all text");
        at_least(&mut self.out, units(literals), 1);
        self.out.truncate(self.out.len() - ";\n".len());

        // The tilde stands for the negated clause.
        self.out.push_str(": ~");
        for hint in hints {
            write!(self.out, " {hint}").expect("a string takes all text");
        }

        self.out.push_str(" ;\n");
    }

    /// Shows that a step of cost `step` from a cost of at least `from` leads to a cost of at
    /// least `to`, by adding up the definitions. If `to` is the bound, no such step exists.
    /// Returns the label of this lemma, or `None` if there is nothing to show.
    ///
    /// `to` must be at most `from + step`.
    fn cost_lemma(&mut self, from: u64, step: u32, to: u64) -> Option<String> {
        let to = to.min(self.invariant.bound);
        if to == 0 {
            return None;
        }

        let label = format!("@k{from}_{step}_{to}");
        if !self.cost_lemmas.insert((from, step, to)) {
            return Some(label);
        }

        write!(self.out, "{label} pol @w{step} ").expect("a string takes all text");
        if let Some(from) = at_cost(from, Time::Before) {
            write!(self.out, "{} + ", only_if(&from)).expect("a string takes all text");
        } else {
            // A literal stands for "at least zero", so this says that the cost is.
            for (weight, digit) in self.digits.terms(Time::Before, false) {
                write!(self.out, "{digit} {weight} * + ").expect("a string takes all text");
            }
        }

        if to < self.invariant.bound {
            let to = Time::After.cost_at_least(to);
            write!(self.out, "{} + ", if_(&to)).expect("a string takes all text");
        } else {
            self.out.push_str("@max^ + ");
        }

        // Larger than any coefficient, so that the division leaves a clause.
        let divisor = 2 * (self.digits.max() + 1) + u128::from(step);
        writeln!(self.out, "{divisor} d ;").expect("a string takes all text");

        Some(label)
    }

    /// Shows that no goal state below the bound is in the region with the given variable.
    /// `reasons` are the constraints that say what the region is.
    fn excludes_goal(&mut self, region: &str, reasons: impl IntoIterator<Item = String>) {
        let hints = [format!("@{GOAL_FAILS}"), only_if(region)];
        let label = format!("@{region}goal");
        self.clause(
            &label,
            [not(GOAL_FAILS), not(region)],
            hints.into_iter().chain(reasons),
        );
    }

    /// The labels of the constraints for operator `op`.
    fn operator_hints(&self, op: usize) -> impl Iterator<Item = String> + use<> {
        (0..self.constraint_counts[op]).map(move |number| operator_label(op, number))
    }

    /// Shows that no step leaves `barrier`, which has the given number.
    fn barrier(&mut self, number: usize, barrier: &Barrier) {
        let bound = self.invariant.bound;
        let [before, after] = Time::BOTH.map(|time| region_variable(Region::Barrier(number), time));
        let mut parts = vec![only_if(&before), if_(&after)];
        parts.extend(self.cost_lemma(barrier.base, 0, barrier.base));

        for (fact, level) in barrier.raised() {
            let mut hints = vec![only_if(&before), frame(fact, true)];
            if level < bound {
                hints.push(if_(&Time::After.affordable(fact, level)));
                hints.push(only_if(&Time::Before.affordable(fact, level)));
                hints.extend(self.cost_lemma(level, 0, level));
            }

            for index in 0..self.adders[fact].len() {
                hints.push(self.effect_lemma(self.adders[fact][index], barrier, level));
            }

            let label = format!("@{after}_{fact}");
            let part = affordable(fact, level, bound, Time::After);
            self.clause(&label, [not(&before), part], hints);
            parts.push(label);
        }

        self.clause(&format!("@{after}step"), [not(&before), after], parts);
        self.excludes_goal(&before, []);
    }

    /// Shows that the effect number `index` only happens in `barrier` if the cost after the
    /// step is at least `level`, where `level` belongs to a fact that the effect adds.
    /// Returns the label of this lemma.
    ///
    /// The condition with the largest level is the reason.
    fn effect_lemma(&mut self, index: usize, barrier: &Barrier, level: u64) -> String {
        let bound = self.invariant.bound;
        let effect = &self.effects[index];
        let raised = |&fact: &usize| barrier.level[fact] > barrier.base;
        let hardest = effect
            .positive_conditions()
            .filter(raised)
            .max_by_key(|&fact| barrier.level[fact]);
        let from = hardest.map_or(barrier.base, |fact| barrier.level[fact]);
        let key = (index, hardest, from, level);
        if let Some(label) = self.effect_lemmas.get(&key) {
            return label.clone();
        }

        let (variable, op) = (effect.variable(), effect.op);
        let mut hints = Vec::new();
        if effect.is_conditional() {
            hints.push(only_if(&variable));
        }

        hints.push(operator_label(op.id.0, 0));
        let reason = match hardest {
            Some(fact) => Some(affordable(fact, from, bound, Time::Before)),
            None => at_cost(from, Time::Before),
        };
        if let Some(fact) = hardest.filter(|_| from < bound) {
            hints.push(only_if(&Time::Before.affordable(fact, from)));
        }

        if from < bound {
            hints.extend(self.cost_lemma(from, op.cost, level));
        }

        let reached = at_cost(level, Time::After).filter(|_| level < bound);
        let clause = [Some(not(&variable)), reason.map(|r| not(&r)), reached];
        let label = format!("@e{}", self.effect_lemmas.len());
        self.clause(&label, clause.into_iter().flatten(), hints);
        self.effect_lemmas.insert(key, label.clone());

        label
    }

    /// Shows that every step from the closed region `closed`, which has the given number,
    /// leads to a region of the invariant.
    fn closed(&mut self, number: usize, closed: &Closed) {
        let region = region_variable(Region::Closed(number), Time::Before);
        let size = Time::Before.at_most(closed.state.0.count_ones(..));
        let state = [only_if(&region), only_if(&size)];
        let mut step_hints = state.to_vec();
        step_hints.push(SOME_OPERATOR.to_owned());
        let mut done = FixedBitSet::with_capacity(self.task.operators.len());
        for &cost in &closed.too_expensive {
            step_hints.extend(self.cost_lemma(closed.cost, cost, self.invariant.bound));
        }

        let steps: Vec<_> = closed
            .steps
            .iter()
            .map(|&(op, target)| {
                done.insert(op.0);
                let op = &self.task.operators[op.0];
                let hints = self.step_hints(closed, op, target);
                (op.id.0, region_variable(target, Time::After), hints)
            })
            .collect();

        // The clauses for single operators are only needed for the one after them.
        self.out.push_str("setlvl 1 ;\n");
        let mut targets = BTreeSet::new();
        for (op, target, hints) in steps {
            let label = format!("@s{op}");
            let clause = [format!("~t{op}"), not(&region), target.clone()];
            self.clause(&label, clause, state.iter().cloned().chain(hints));
            step_hints.push(label);
            targets.insert(target);
        }

        self.out.push_str("setlvl 0 ;\n");
        let others = (0..self.task.operators.len()).filter(|&op| !done.contains(op));
        step_hints.extend(others.map(|op| operator_label(op, 0)));
        let clause = [not(STEP_FAILS), not(&region)].into_iter().chain(targets);
        self.clause(&format!("@{region}step"), clause, step_hints);
        self.out.push_str("wiplvl 1 ;\n");
        self.excludes_goal(&region, [only_if(&size)]);
    }

    /// The constraints that show that `op` leads from `closed` to `target`. Adds the cost
    /// lemmas among them.
    fn step_hints(&mut self, closed: &Closed, op: &Operator, target: Region) -> Vec<String> {
        let next = closed.state.apply(op);
        let mut hints: Vec<String> = self.operator_hints(op.id.0).collect();
        for (number, _) in op.conditional.iter().enumerate() {
            let effect = format!("u{}_{number}", op.id.0);
            hints.extend([only_if(&effect), if_(&effect)]);
        }

        hints.push(ONE_OPERATOR.to_owned());
        hints.extend(self.frame_hints(&closed.state, &next));
        hints.extend(self.target_hints(closed.cost, op.cost, &next, target));

        hints
    }

    /// The constraints that show which facts of `state` stay as they are in `next`.
    fn frame_hints(&self, state: &State, next: &State) -> Vec<String> {
        let mut hints = Vec::new();
        for fact in 0..self.task.num_facts() {
            let holds = state.0.contains(fact);
            if holds != next.0.contains(fact) {
                continue;
            }

            let effects = if holds { &self.deleters } else { &self.adders };
            let conditional = effects[fact].iter().map(|&index| &self.effects[index]);
            let conditional = conditional.filter(|effect| effect.is_conditional());
            hints.extend(conditional.map(|effect| only_if(&effect.variable())));
            hints.push(frame(fact, !holds));
        }

        hints
    }

    /// The constraints that show that `target` holds the state `next` after a step of cost
    /// `step` from the cost `from`. Adds the cost lemmas among them.
    fn target_hints(&mut self, from: u64, step: u32, next: &State, target: Region) -> Vec<String> {
        let invariant = self.invariant;
        let variable = region_variable(target, Time::After);
        let mut hints = Vec::new();
        match target {
            Region::Closed(number) => {
                hints.extend(self.cost_lemma(from, step, invariant.closed[number].cost));
                hints.push(if_(&Time::After.at_most(next.0.count_ones(..))));
            }
            Region::Barrier(number) => {
                let barrier = &invariant.barriers[number];
                let levels = next.0.ones().map(|fact| barrier.level[fact]);
                let levels: BTreeSet<u64> = levels.chain([barrier.base]).collect();
                for level in levels {
                    hints.extend(self.cost_lemma(from, step, level));
                }

                let affordable = barrier.raised().filter(|&(_, l)| l < invariant.bound);
                hints.extend(affordable.map(|(f, l)| if_(&Time::After.affordable(f, l))));
            }
        }

        hints.push(if_(&variable));
        hints
    }
}
