//! Chooses small sets of variables and projects the task onto them.

use std::cell::RefCell;

use rustc_hash::{FxHashMap, FxHashSet};
use sas_plus::{Abstraction, Effect, Fact, Operator, Projection, State, Task, Variable};

/// The most variables in one projection.
const MAX_VARIABLES: usize = 3;

/// The most abstract states in one projection.
const MAX_STATES: usize = 10_000;

/// The most transitions in all projections together, plus the operator effects read to build
/// them. Bounds memory and preparation time.
const MAX_SIZE: usize = 1_000_000;

/// A projection of the task that knows only the operators that change its variables. The
/// others are loops in it and need no share of the costs.
pub(super) struct Projected {
    /// The variables of the full task, sorted.
    variables: Vec<usize>,
    /// The projection of the reduced task. Its labels are positions in `operators`.
    projection: Projection,
    /// The operators of the full task that change one of `variables`.
    operators: Vec<usize>,
    /// The values of `variables` in the state that is looked up, reused between lookups. Has
    /// one more value for [`outside`].
    values: RefCell<State>,
}

impl Projected {
    /// Projects `task` onto `variables` with the `operators` that change one of them.
    fn new(task: &Task, variables: Vec<usize>, operators: Vec<usize>) -> Self {
        let reduced = Task {
            variables: variables
                .iter()
                .map(|&var| Variable::new("", task.variables[var].domain_size))
                .chain([Variable::new("", 2)])
                .collect(),
            operators: operators
                .iter()
                .map(|&op| reduce(&task.operators[op], &variables))
                .collect(),
            initial: State(vec![0; variables.len() + 1]),
            goal: inside(&task.goal, &variables),
            axioms: Vec::new(),
        };

        Self {
            projection: Projection::new(&reduced, (0..variables.len()).collect()),
            values: RefCell::new(reduced.initial),
            variables,
            operators,
        }
    }

    /// The number of transitions.
    pub(super) fn num_transitions(&self) -> usize {
        self.projection.lts().transitions.len()
    }

    /// The abstract state of a state of the full task.
    pub(super) fn rank(&self, state: &State) -> usize {
        let mut values = self.values.borrow_mut();
        for (value, &var) in values.0.iter_mut().zip(&self.variables) {
            *value = state.0[var];
        }

        self.projection.rank(&values)
    }

    /// The goal distance of each abstract state under `costs`, by operator of the full task.
    pub(super) fn goal_distances(&self, costs: &[u64]) -> Vec<Option<u64>> {
        let costs: Vec<u64> = self.operators.iter().map(|&op| costs[op]).collect();

        self.projection.lts().goal_distances(&costs)
    }

    /// The least cost of each of `operators` that keeps the goal distances `distances`.
    pub(super) fn saturated(&self, distances: &[Option<u64>]) -> Vec<u64> {
        let mut saturated = vec![0; self.operators.len()];
        for transition in &self.projection.lts().transitions {
            if let (Some(from), Some(to)) = (distances[transition.src], distances[transition.dst]) {
                let cost: &mut u64 = &mut saturated[transition.label];
                *cost = (*cost).max(from.saturating_sub(to));
            }
        }

        saturated
    }

    /// Takes the costs `used`, from [`Projected::saturated`], from the `remaining` costs of the
    /// full task.
    pub(super) fn subtract(&self, used: &[u64], remaining: &mut [u64]) {
        for (&op, used) in self.operators.iter().zip(used) {
            remaining[op] -= used;
        }
    }
}

/// Projects `task` onto single goal variables, then onto these with one and two variables they
/// depend on, until the limits are reached. A projection without a goal variable would only
/// ever estimate 0.
///
/// Derived variables are in no projection, which ignores what depends on them. This keeps the
/// estimate admissible, but a goal of derived facts alone is estimated as 0.
pub(super) fn projections(task: &Task) -> Vec<Projected> {
    let changing = operators_by_changed_variable(task);
    let mut budget = MAX_SIZE;
    let mut projections = Vec::new();
    let mut causes_of: FxHashMap<usize, Vec<usize>> = FxHashMap::default();

    let goal = task.goal.iter().map(|fact| fact.var);
    let mut patterns: Vec<Vec<usize>> = goal
        .filter(|&var| !task.variables[var].is_derived())
        .map(|var| vec![var])
        .collect();
    let mut seen: FxHashSet<Vec<usize>> = patterns.iter().cloned().collect();
    for size in 1..=MAX_VARIABLES {
        let mut larger = Vec::new();
        for pattern in patterns {
            if budget == 0 {
                return projections;
            }

            let mut operators: Vec<usize> =
                (pattern.iter().flat_map(|&var| &changing[var]).copied()).collect();
            operators.sort_unstable();
            operators.dedup();
            let Some(size_used) = projection_size(task, &pattern, &operators, budget) else {
                // Rejecting a pattern takes time as well.
                budget = budget.saturating_sub(operators.len());
                continue;
            };

            if size < MAX_VARIABLES {
                for &var in &pattern {
                    let causes = causes_of
                        .entry(var)
                        .or_insert_with(|| causes(task, var, &changing));
                    larger.extend(extensions(causes, &pattern, &mut seen));
                }
            }
            budget -= size_used;
            projections.push(Projected::new(task, pattern, operators));
        }
        patterns = larger;
    }

    projections
}

/// The operators that have an effect on each variable.
fn operators_by_changed_variable(task: &Task) -> Vec<Vec<usize>> {
    let mut changing = vec![Vec::new(); task.variables.len()];
    for (index, op) in task.operators.iter().enumerate() {
        for effect in &op.eff {
            let operators: &mut Vec<usize> = &mut changing[effect.fact.var];
            if operators.last() != Some(&index) {
                operators.push(index);
            }
        }
    }

    changing
}

/// The variables that `var` depends on: those in the preconditions, the other effects and the
/// conditions of the effects on `var` of the operators that change it. Sorted, and without
/// variables that no operator changes. `changing` lists the operators that change each
/// variable.
///
/// Apart from that, these are the predecessors of `var` in the causal graph. [`sas_plus::CausalGraph`] lists
/// every pair of effects of every operator, which is too slow for operators with thousands.
fn causes(task: &Task, var: usize, changing: &[Vec<usize>]) -> Vec<usize> {
    let mut causes = FxHashSet::default();
    for &op in &changing[var] {
        let op = &task.operators[op];
        let on_var = op.eff.iter().filter(|effect| effect.fact.var == var);
        causes.extend(op.pre.iter().map(|fact| fact.var));
        causes.extend(op.eff.iter().map(|effect| effect.fact.var));
        causes.extend(on_var.flat_map(|effect| effect.conditions.iter().map(|fact| fact.var)));
    }

    causes.retain(|&cause| cause != var && !changing[cause].is_empty());
    let mut causes: Vec<usize> = causes.into_iter().collect();
    causes.sort_unstable();
    causes
}

/// The patterns with one of `causes` added to `pattern`, without those in `seen`, to which they
/// are added.
fn extensions(
    causes: &[usize],
    pattern: &[usize],
    seen: &mut FxHashSet<Vec<usize>>,
) -> Vec<Vec<usize>> {
    let new_causes = causes.iter().filter(|cause| !pattern.contains(cause));
    let mut extended = Vec::new();
    for &cause in new_causes {
        let mut larger = pattern.to_vec();
        larger.push(cause);
        larger.sort_unstable();
        if seen.insert(larger.clone()) {
            extended.push(larger);
        }
    }

    extended
}

/// An upper bound on the transitions of the projection onto `pattern`, plus the number of
/// effects of `operators`. `None` if that is more than `limit`, or if the projection has too
/// many abstract states.
fn projection_size(
    task: &Task,
    pattern: &[usize],
    operators: &[usize],
    limit: usize,
) -> Option<usize> {
    let size = |var: usize| task.variables[var].domain_size as usize;
    let states = pattern
        .iter()
        .try_fold(1_usize, |product, &var| product.checked_mul(size(var)))
        .filter(|&states| states <= MAX_STATES)?;

    let mut total = 0;
    for &op in operators {
        let op = &task.operators[op];
        let fixed: usize = inside_vars(&op.pre, pattern).map(size).product();
        // A conditional effect may or may not fire, which at most doubles the successors.
        let conditional = op.eff.iter().filter(|e| !e.conditions.is_empty());
        let uncertain = conditional
            .filter(|effect| pattern.contains(&effect.fact.var))
            .count();
        let successors = 1_usize.checked_shl(u32::try_from(uncertain).ok()?)?;

        total += op.eff.len() + (states / fixed).checked_mul(successors.min(states))?;
        if total > limit {
            return None;
        }
    }

    Some(total)
}

/// The variables of `facts` that are in `pattern`.
fn inside_vars<'a>(facts: &'a [Fact], pattern: &'a [usize]) -> impl Iterator<Item = usize> + 'a {
    let vars = facts.iter().map(|fact| fact.var);

    vars.filter(|var| pattern.contains(var))
}

/// The `facts` on `variables`, with each variable replaced by its position there.
fn inside(facts: &[Fact], variables: &[usize]) -> Vec<Fact> {
    let position = |var: usize| variables.iter().position(|&inside| inside == var);

    facts
        .iter()
        .filter_map(|fact| Some(Fact::new(position(fact.var)?, fact.value)))
        .collect()
}

/// `op` as it looks when only `variables` are known.
///
/// A condition of an effect on any other variable becomes a condition on the [`outside`]
/// variable, so that the projection treats the effect as uncertain.
fn reduce(op: &Operator, variables: &[usize]) -> Operator {
    let effects = op.eff.iter().filter_map(|effect| {
        let fact = *inside(&[effect.fact], variables).first()?;
        let mut conditions = inside(&effect.conditions, variables);
        if conditions.len() < effect.conditions.len() {
            conditions.push(outside(variables));
        }
        Some(Effect { conditions, fact })
    });

    Operator {
        name: String::new(),
        pre: inside(&op.pre, variables),
        eff: effects.collect(),
        cost: op.cost,
    }
}

/// A condition on the variable that follows `variables` in the reduced task and stands for
/// everything outside them.
fn outside(variables: &[usize]) -> Fact {
    Fact::new(variables.len(), 0)
}
