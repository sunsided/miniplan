//! Leaves out the variables of a SAS+ task that never change.

use rustc_hash::FxHashSet;
use sas_plus::{Effect, Fact, State as SasState, Task as SasTask};

use crate::finite_domain::{Encoding, contradictory};
use crate::task::OpId;

/// The part of an [`Encoding`] that changes.
pub(crate) struct Changing {
    /// The task without its constant variables, and without the operators and effects that
    /// their values rule out.
    pub(crate) task: SasTask,
    /// The grounded operator for each encoded one.
    pub(crate) operator_ids: Vec<OpId>,
}

impl Changing {
    /// Reduces `encoding` to the variables that some operator changes. Returns `None` if the
    /// goal can never hold.
    pub(crate) fn new(encoding: Encoding) -> Option<Self> {
        let Encoding {
            task, operator_ids, ..
        } = encoding;
        if contradictory(&task.goal) {
            return None;
        }

        let constants = Constants::new(&task);
        let goal = constants.reduce(task.goal)?;
        let mut operators = Vec::new();
        let mut ids = Vec::new();
        for (mut op, id) in task.operators.into_iter().zip(operator_ids) {
            let Some(pre) = constants.reduce(op.pre) else {
                continue;
            };
            op.pre = pre;
            op.eff.retain_mut(|effect| {
                let conditions = constants.reduce(std::mem::take(&mut effect.conditions));
                effect.fact = constants.renumber(effect.fact);
                conditions.is_some_and(|conditions| {
                    effect.conditions = conditions;
                    true
                })
            });
            remove_overwritten(&mut op.eff);
            operators.push(op);
            ids.push(id);
        }

        let task = SasTask {
            variables: constants.changing(task.variables),
            operators,
            initial: SasState(constants.changing(task.initial.0)),
            goal,
            axioms: Vec::new(),
        };

        Some(Self {
            task,
            operator_ids: ids,
        })
    }
}

/// Removes the effects that a later unconditional effect on the same variable overwrites.
///
/// Conditions on constants are gone by now, which can leave a variable with two unconditional
/// effects. A well-formed task has at most one.
fn remove_overwritten(effects: &mut Vec<Effect>) {
    let mut settled = FxHashSet::default();
    effects.reverse();
    effects.retain(|effect| {
        let last = !settled.contains(&effect.fact.var);
        if effect.conditions.is_empty() {
            settled.insert(effect.fact.var);
        }

        last
    });
    effects.reverse();
}

/// Which variables of a task are constant, and the new numbers of the others.
struct Constants {
    /// The initial value of each variable.
    initial: Vec<u32>,
    /// The number of each variable without the constant ones. `None` for a constant.
    numbers: Vec<Option<usize>>,
}

impl Constants {
    /// Finds the variables that no effect of `task` assigns.
    fn new(task: &SasTask) -> Self {
        let mut changes = vec![false; task.variables.len()];
        for effect in task.operators.iter().flat_map(|op| &op.eff) {
            changes[effect.fact.var] = true;
        }

        let mut count = 0;
        let numbers = changes.into_iter().map(|changes| {
            changes.then(|| {
                count += 1;
                count - 1
            })
        });

        Self {
            initial: task.initial.0.clone(),
            numbers: numbers.collect(),
        }
    }

    /// `conditions` without those on constants. `None` if a constant has another value.
    fn reduce(&self, mut conditions: Vec<Fact>) -> Option<Vec<Fact>> {
        let is_constant = |fact: &Fact| self.numbers[fact.var].is_none();
        let is_false = |fact: &Fact| is_constant(fact) && self.initial[fact.var] != fact.value;
        if conditions.iter().any(is_false) {
            return None;
        }

        conditions.retain(|fact| !is_constant(fact));
        for fact in &mut conditions {
            *fact = self.renumber(*fact);
        }

        Some(conditions)
    }

    /// `fact` with the new number of its variable, which is not a constant.
    ///
    /// # Panics
    ///
    /// Panics if the variable is a constant.
    fn renumber(&self, fact: Fact) -> Fact {
        let number = self.numbers[fact.var].expect("the variable changes");

        Fact::new(number, fact.value)
    }

    /// The entries of `per_variable` that belong to variables that change.
    fn changing<T>(&self, per_variable: Vec<T>) -> Vec<T> {
        let numbered = per_variable.into_iter().zip(&self.numbers);
        numbered
            .filter_map(|(entry, number)| number.map(|_| entry))
            .collect()
    }
}
