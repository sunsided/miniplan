//! Encodes a grounded [`Task`] as a SAS+ task, the input of the SAS+ based heuristics
//! and searches.
//!
//! Each variable stands for a group of facts of which at most one holds at a time. Its value
//! is [`NONE`] if none of them holds, otherwise one more than the position of the true fact.

mod changing;
mod mutex;

use rustc_hash::FxHashSet;
use sas_plus::{Axiom, Effect, Fact, Operator, State as SasState, Task as SasTask, Variable};

use crate::error::MiniplanError;
use crate::task::{self, OpId, State, Task};

pub(crate) use changing::Changing;

/// The value of a variable none of whose facts holds.
pub(crate) const NONE: u32 = 0;

/// A SAS+ version of a grounded task.
pub(crate) struct Encoding {
    /// The encoded task. Operators that can never be applied are left out, so its operator
    /// indices are not those of the grounded task.
    ///
    /// The goal may be contradictory, which [`SasTask::validate`] reports; then the grounded
    /// task has no plan either.
    pub(crate) task: SasTask,
    /// The grounded operator for each encoded one.
    pub(crate) operator_ids: Vec<OpId>,
    /// The assignment that stands for each fact being true, by fact index.
    fact_values: Vec<Fact>,
}

impl Encoding {
    /// Encodes `task` with one two-valued variable per fact: variable `i` is fact `i`.
    pub(crate) fn two_valued(task: &Task) -> Self {
        Self::new(task, (0..task.facts.len()).map(|fact| vec![fact]).collect())
    }

    /// Encodes `task` with one variable per mutex group, and a two-valued variable for each
    /// fact that is in no group, that some condition needs to be false or that is derived.
    ///
    /// Only states reachable from the initial state have an encoding: in other states two
    /// facts of a group may hold.
    pub(crate) fn with_mutex_groups(task: &Task) -> Self {
        let mut alone = negated_facts(task);
        for axiom in &task.axioms {
            alone.set(axiom.head, true);
        }
        for comparison in &task.comparisons {
            alone.set(comparison.fact, true);
        }
        let mut candidates = mutex::groups(task);
        let mut free: FxHashSet<usize> = (0..task.facts.len()).collect();
        for fact in alone.0.ones() {
            free.remove(&fact);
        }

        let mut groups = Vec::new();
        while let Some(largest) = take_largest(&mut candidates, &free) {
            for fact in &largest {
                free.remove(fact);
            }
            groups.push(largest);
        }

        groups.extend(alone.0.ones().map(|fact| vec![fact]));
        let mut single: Vec<usize> = free.into_iter().collect();
        single.sort_unstable();
        groups.extend(single.into_iter().map(|fact| vec![fact]));

        Self::new(task, groups)
    }

    /// Encodes `task` with one variable per group. `groups` partitions the facts, and at most
    /// one fact of a group holds in any reachable state.
    ///
    /// SAS+ has no numbers. A comparison becomes a derived fact that always holds, so the
    /// result is only good for a lower bound; see [`reject_numeric`]. A fact some condition needs to be
    /// false, or that is derived, is alone in its group.
    fn new(task: &Task, groups: Vec<Vec<usize>>) -> Self {
        let mut encoding = Self {
            fact_values: vec![Fact::new(0, NONE); task.facts.len()],
            operator_ids: Vec::new(),
            task: SasTask {
                variables: Vec::with_capacity(groups.len()),
                operators: Vec::new(),
                initial: SasState(Vec::new()),
                goal: Vec::new(),
                axioms: Vec::new(),
            },
        };

        for (var, group) in groups.into_iter().enumerate() {
            let mut size = 1;
            for fact in group {
                encoding.fact_values[fact] = Fact::new(var, size);
                size += 1;
            }
            let variable = Variable::new(format!("var{var}"), size);
            encoding.task.variables.push(variable);
        }

        encoding.task.initial = encoding.state(&task.init);
        for axiom in &task.axioms {
            encoding.push_axiom(axiom);
        }
        for comparison in &task.comparisons {
            let always = task::Axiom {
                head: comparison.fact,
                pos: State::empty(),
                neg: State::empty(),
                layer: 0,
            };
            encoding.push_axiom(&always);
        }
        encoding.task.goal = encoding.conditions(&task.goal_pos, &task.goal_neg);
        (encoding.operator_ids, encoding.task.operators) = task
            .operators
            .iter()
            .filter_map(|op| Some((op.id, encoding.operator(op)?)))
            .unzip();

        encoding
    }

    /// Encodes one axiom, unless its conditions can never hold. In SAS+, the initial value of
    /// a derived variable is the one it has when no axiom fires.
    ///
    /// # Panics
    ///
    /// Panics if the task has 2^32 layers.
    fn push_axiom(&mut self, axiom: &task::Axiom) {
        let head = self.fact_values[axiom.head.0];
        let layer = u32::try_from(axiom.layer).expect("fewer layers than facts");
        self.task.variables[head.var].axiom_layer = Some(layer);
        self.task.initial.0[head.var] = NONE;

        let conditions = self.conditions(&axiom.pos, &axiom.neg);
        if !contradictory(&conditions) {
            self.task.axioms.push(Axiom { conditions, head });
        }
    }

    /// The complete assignment for `state`.
    pub(crate) fn state(&self, state: &State) -> SasState {
        let mut values = vec![NONE; self.task.variables.len()];
        for fact in state.0.ones() {
            let Fact { var, value } = self.fact_values[fact];
            values[var] = value;
        }

        SasState(values)
    }

    /// The sorted assignments that make the facts of `pos` true and those of `neg` false.
    fn conditions(&self, pos: &State, neg: &State) -> Vec<Fact> {
        let pos = pos.0.ones().map(|fact| self.fact_values[fact]);
        let neg = neg.0.ones().map(|fact| self.falsified(fact));
        let mut conditions: Vec<Fact> = pos.chain(neg).collect();
        conditions.sort_unstable();
        conditions.dedup();

        conditions
    }

    /// The assignment of the variable of `fact` in which none of its facts holds.
    fn falsified(&self, fact: usize) -> Fact {
        Fact::new(self.fact_values[fact].var, NONE)
    }

    /// Encodes one operator; `None` if its precondition can never hold.
    ///
    /// The last effect on a variable wins in SAS+, so all deletes come before all adds, as in
    /// [`State::apply`].
    fn operator(&self, op: &task::Operator) -> Option<Operator> {
        let pre = self.conditions(&op.pre_pos, &op.pre_neg);
        if contradictory(&pre) {
            return None;
        }

        let mut deletes = Vec::new();
        let mut adds: Vec<Effect> = op
            .add
            .0
            .ones()
            .map(|fact| Effect::new(self.fact_values[fact]))
            .collect();
        let added: FxHashSet<usize> = adds.iter().map(|effect| effect.fact.var).collect();

        self.push_deletes(&op.del, &[], &pre, &mut deletes);
        for cond in &op.conditional {
            let when = self.conditions(&cond.cond_pos, &cond.cond_neg);
            self.push_deletes(&cond.del, &when, &pre, &mut deletes);
            adds.extend(cond.add.0.ones().map(|fact| Effect {
                conditions: when.clone(),
                fact: self.fact_values[fact],
            }));
        }

        let mut eff = deletes;
        eff.retain(|effect| !added.contains(&effect.fact.var));
        eff.extend(adds);
        eff.retain(|effect| !contradictory(&effect.conditions));

        Some(Operator {
            name: op.name.clone(),
            pre,
            eff,
            cost: op.cost,
        })
    }

    /// Appends the effects that delete `facts` under the condition `when`.
    ///
    /// Deleting a fact changes its variable only if that fact is the one that holds. This
    /// becomes a condition of the effect, unless the precondition `pre` ensures it or the
    /// variable has no other fact.
    fn push_deletes(&self, facts: &State, when: &[Fact], pre: &[Fact], effects: &mut Vec<Effect>) {
        for fact in facts.0.ones() {
            let value = self.fact_values[fact];
            let mut conditions = when.to_vec();
            let certain = self.task.variables[value.var].domain_size == 2 || pre.contains(&value);
            if !certain && !conditions.contains(&value) {
                conditions.push(value);
                conditions.sort_unstable();
            }

            effects.push(Effect {
                conditions,
                fact: self.falsified(fact),
            });
        }
    }
}

/// Rejects tasks with numeric conditions, which [`Encoding`] does not represent exactly.
///
/// # Errors
///
/// Returns [`MiniplanError::Unsupported`] if `task` has comparisons.
pub(crate) fn reject_numeric(task: &Task) -> Result<(), MiniplanError> {
    if task.comparisons.is_empty() {
        Ok(())
    } else {
        Err(MiniplanError::Unsupported(
            "numeric conditions, in this planner or in proofs".into(),
        ))
    }
}

/// The facts that a precondition, an effect condition, an axiom or the goal needs to be false.
pub(crate) fn negated_facts(task: &Task) -> State {
    let mut negated = task.goal_neg.clone();
    for op in &task.operators {
        negated.0.union_with(&op.pre_neg.0);
        for cond in &op.conditional {
            negated.0.union_with(&cond.cond_neg.0);
        }
    }

    for axiom in &task.axioms {
        negated.0.union_with(&axiom.neg.0);
    }

    negated
}

/// Reduces every group in `candidates` to its `free` facts and removes the largest one with at
/// least two. Groups that got smaller than that are dropped.
fn take_largest(candidates: &mut Vec<Vec<usize>>, free: &FxHashSet<usize>) -> Option<Vec<usize>> {
    for group in candidates.iter_mut() {
        group.retain(|fact| free.contains(fact));
    }
    candidates.retain(|group| group.len() >= 2);

    let sizes = candidates.iter().map(Vec::len).enumerate();
    let (largest, _) = sizes.max_by_key(|&(index, size)| (size, std::cmp::Reverse(index)))?;
    Some(candidates.swap_remove(largest))
}

/// Whether sorted `conditions` ask for two values of one variable.
fn contradictory(conditions: &[Fact]) -> bool {
    conditions.windows(2).any(|pair| pair[0].var == pair[1].var)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::ground::ground;
    use crate::pddl_io::load_combined_str;
    use crate::random_task::random_task_with_axioms;

    /// Checks for `encoding` that along every path of `depth` steps the same operators apply
    /// and lead to the same states, and that goal states agree. Returns the states reached.
    fn check_simulation(task: &Task, encoding: &Encoding, depth: usize) -> usize {
        let encoded = &encoding.task;
        let mut layer = vec![task.init.clone()];
        for _ in 0..depth {
            let mut next = Vec::new();
            for state in &layer {
                let sas = encoding.state(state);
                let is_goal = state.satisfies(&task.goal_pos, &task.goal_neg);
                assert_eq!(is_goal, encoded.is_goal(&sas));

                for op in &task.operators {
                    let index = encoding.operator_ids.iter().position(|&id| id == op.id);
                    let applies = index.is_some_and(|i| encoded.is_applicable(i, &sas));
                    assert_eq!(state.applicable(op), applies);
                    if let Some(i) = index.filter(|_| applies) {
                        let successor = task.successor(state, op);
                        assert_eq!(encoding.state(&successor), encoded.apply(i, &sas));
                        next.push(successor);
                    }
                }
            }
            layer = next;
        }

        layer.len()
    }

    proptest! {
        /// Both encodings simulate tasks with derived facts. The SAS+ library evaluates the
        /// axioms on its own, so this also checks [`Task::derive`].
        #[test]
        fn encodings_simulate_derived_facts(task in random_task_with_axioms()) {
            for encoding in [Encoding::two_valued(&task), Encoding::with_mutex_groups(&task)] {
                prop_assert_eq!(encoding.state(&task.init), encoding.task.initial_state());
                check_simulation(&task, &encoding, 3);
            }
        }
    }

    /// Both encodings simulate a task with conditional effects, facts that are deleted and
    /// added at once, negative conditions, and a group of mutex facts that is left without a
    /// true one by a delete that is not a precondition.
    #[test]
    fn encodings_simulate_the_task() {
        let (domain, problem) = load_combined_str(
            "(define (domain d) (:requirements :adl)
               (:predicates (a) (b) (c) (at ?x) (link ?x ?y))
               (:action x :parameters () :precondition (not (c))
                 :effect (and (a) (not (b)) (when (a) (and (b) (not (a))))))
               (:action y :parameters () :precondition (or (a) (b))
                 :effect (and (c) (not (a)) (when (not (b)) (b))))
               (:action z :parameters () :effect (and (not (c)) (when (c) (a))))
               (:action go :parameters (?x ?y) :precondition (and (at ?x) (link ?x ?y))
                 :effect (and (not (at ?x)) (at ?y)))
               (:action jump :parameters (?x ?y) :precondition (and (a) (link ?x ?y))
                 :effect (when (at ?x) (and (not (at ?x)) (at ?y))))
               (:action lose :parameters (?x ?y) :precondition (link ?x ?y)
                 :effect (not (at ?x))))
             (define (problem p) (:domain d) (:objects k l m)
               (:init (b) (at k) (link k l) (link l m) (link m k))
               (:goal (and (a) (not (c)) (at m))))",
        )
        .expect("source parses");
        let task = ground(&domain, &problem).expect("grounds");

        let two_valued = Encoding::two_valued(&task);
        assert_eq!(two_valued.task.variables.len(), task.facts.len());
        two_valued.task.validate().expect("well-formed");
        assert_ne!(check_simulation(&task, &two_valued, 4), 0);

        let grouped = Encoding::with_mutex_groups(&task);
        let sizes: Vec<u32> = (grouped.task.variables.iter())
            .map(|variable| variable.domain_size)
            .collect();
        assert_eq!(
            sizes.iter().max(),
            Some(&4),
            "`at` has one variable: {sizes:?}"
        );
        grouped.task.validate().expect("well-formed");
        assert_ne!(check_simulation(&task, &grouped, 4), 0);
    }
}
