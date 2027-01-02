//! Leaves out the variables of a SAS+ task that never change.

use rustc_hash::FxHashSet;
use sas_plus::{Axiom, Effect, Fact, State as SasState, Task as SasTask};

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
    /// Reduces `encoding` to the variables that some operator or axiom changes. Returns `None` if the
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

        let axioms = task.axioms.into_iter().filter_map(|axiom| {
            Some(Axiom {
                conditions: constants.reduce(axiom.conditions)?,
                head: constants.renumber(axiom.head),
            })
        });
        let axioms = axioms.collect();

        let task = SasTask {
            variables: constants.changing(task.variables),
            operators,
            initial: SasState(constants.changing(task.initial.0)),
            goal,
            axioms,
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
    /// Finds the variables that no effect and no axiom of `task` assigns.
    fn new(task: &SasTask) -> Self {
        let mut changes = vec![false; task.variables.len()];
        for effect in task.operators.iter().flat_map(|op| &op.eff) {
            changes[effect.fact.var] = true;
        }
        for axiom in &task.axioms {
            changes[axiom.head.var] = true;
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

#[cfg(test)]
mod tests {
    use sas_plus::{Operator, Variable};

    use super::*;

    /// A task with the constant variable 0, which is 1, and the variables 1 and 2, which
    /// change. The first operator needs the constant to be 0. The second one sets variable 2
    /// to 1 and then, if the constant is 1, to 2.
    fn encoding(goal: Vec<Fact>) -> Encoding {
        let when = |value, fact| Effect {
            conditions: vec![Fact::new(0, value)],
            fact,
        };
        let operator = |pre, eff| Operator {
            name: "op".into(),
            pre,
            eff,
            cost: 1,
        };
        let impossible = operator(vec![Fact::new(0, 0)], vec![Effect::new(Fact::new(1, 0))]);
        let possible = operator(
            vec![Fact::new(0, 1), Fact::new(1, 0)],
            vec![
                Effect::new(Fact::new(2, 1)),
                when(1, Fact::new(2, 2)),
                when(0, Fact::new(2, 0)),
            ],
        );

        Encoding {
            task: SasTask {
                variables: vec![
                    Variable::new("constant", 2),
                    Variable::new("first", 2),
                    Variable::new("second", 3),
                ],
                operators: vec![impossible, possible],
                initial: SasState(vec![1, 0, 0]),
                goal,
                axioms: vec![],
            },
            operator_ids: vec![OpId(3), OpId(7)],
            fact_values: vec![],
        }
    }

    /// Constants disappear with all that they decide, the other variables are renumbered, and
    /// of two effects that became unconditional the last one stays.
    #[test]
    fn leaves_out_constants() {
        let goal = vec![Fact::new(0, 1), Fact::new(2, 2)];
        let changing = Changing::new(encoding(goal)).expect("the goal is possible");
        let task = changing.task;

        task.validate().expect("well-formed");
        assert_eq!(changing.operator_ids, [OpId(7)]);
        assert_eq!(task.initial, SasState(vec![0, 0]));
        assert_eq!(task.goal, [Fact::new(1, 2)]);
        assert_eq!(task.operators.len(), 1);
        assert_eq!(task.operators[0].pre, [Fact::new(0, 0)]);
        assert_eq!(task.operators[0].eff, [Effect::new(Fact::new(1, 2))]);
    }

    /// A goal is given up if a constant has another value, or if it is contradictory.
    #[test]
    fn rejects_impossible_goals() {
        assert!(Changing::new(encoding(vec![Fact::new(0, 0)])).is_none());
        assert!(Changing::new(encoding(vec![Fact::new(2, 1), Fact::new(2, 2)])).is_none());
    }
}
