//! Encodes a grounded [`Task`] as a SAS+ task, the input of the sibling heuristic crates.
//!
//! Every fact becomes a variable with the values [`FALSE`] and [`TRUE`], so negative
//! conditions are ordinary conditions. Operators keep their indices.

use sas_plus::{Effect, Fact, Operator, State as SasState, Task as SasTask, Variable};

use crate::task::{self, State, Task};

/// The value of a variable whose fact does not hold.
pub(crate) const FALSE: u32 = 0;

/// The value of a variable whose fact holds.
pub(crate) const TRUE: u32 = 1;

/// Encodes `task`; variable `i` is fact `i` and operator `i` is operator `i`.
///
/// A contradictory precondition or goal, which needs a fact both true and false, is kept as
/// it is, so [`SasTask::validate`] rejects such a task.
pub(crate) fn encode(task: &Task) -> SasTask {
    SasTask {
        variables: task
            .facts
            .iter()
            .map(|fact| Variable::new(format!("{}({})", fact.predicate, fact.args.join(",")), 2))
            .collect(),
        operators: task.operators.iter().map(encode_operator).collect(),
        initial: encode_state(&task.init),
        goal: conditions(&task.goal_pos, &task.goal_neg),
        axioms: Vec::new(),
    }
}

/// The complete assignment for `state`.
pub(crate) fn encode_state(state: &State) -> SasState {
    SasState(
        (0..state.0.len())
            .map(|fact| if state.0.contains(fact) { TRUE } else { FALSE })
            .collect(),
    )
}

/// The assignments that make the facts of `pos` true and those of `neg` false.
fn conditions(pos: &State, neg: &State) -> Vec<Fact> {
    let pos = pos.0.ones().map(|fact| Fact::new(fact, TRUE));

    pos.chain(neg.0.ones().map(|fact| Fact::new(fact, FALSE)))
        .collect()
}

/// Encodes one operator.
///
/// The last effect on a variable wins in SAS+, so all deletes come before all adds, as in
/// [`State::apply`].
fn encode_operator(op: &task::Operator) -> Operator {
    let mut eff: Vec<Effect> = op
        .del
        .0
        .ones()
        .filter(|&fact| !op.add.0.contains(fact))
        .map(|fact| Effect::new(Fact::new(fact, FALSE)))
        .collect();
    let conditional = |value: u32| {
        op.conditional.iter().flat_map(move |cond| {
            let facts = if value == TRUE { &cond.add } else { &cond.del };
            facts.0.ones().map(move |fact| Effect {
                conditions: conditions(&cond.cond_pos, &cond.cond_neg),
                fact: Fact::new(fact, value),
            })
        })
    };

    eff.extend(conditional(FALSE));
    eff.extend(
        op.add
            .0
            .ones()
            .map(|fact| Effect::new(Fact::new(fact, TRUE))),
    );
    eff.extend(conditional(TRUE));

    Operator {
        name: op.name.clone(),
        pre: conditions(&op.pre_pos, &op.pre_neg),
        eff,
        cost: op.cost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::ground;
    use crate::pddl_io::load_combined_str;

    /// Along every path of three steps, the encoding allows the same operators and reaches
    /// the same states, with conditional effects and facts that are deleted and added.
    #[test]
    fn encoding_simulates_the_task() {
        let (domain, problem) = load_combined_str(
            "(define (domain d) (:requirements :adl) (:predicates (a) (b) (c))
               (:action x :parameters () :precondition (not (c))
                 :effect (and (a) (not (b)) (when (a) (and (b) (not (a))))))
               (:action y :parameters () :precondition (or (a) (b))
                 :effect (and (c) (not (a)) (when (not (b)) (b))))
               (:action z :parameters () :effect (and (not (c)) (when (c) (a)))))
             (define (problem p) (:domain d) (:init (b)) (:goal (and (a) (not (c)))))",
        )
        .expect("source parses");
        let task = ground(&domain, &problem).expect("grounds");
        let encoded = encode(&task);
        encoded.validate().expect("encoding is well-formed");

        let mut layer = vec![task.init.clone()];
        for _ in 0..3 {
            let mut next = Vec::new();
            for state in &layer {
                let sas = encode_state(state);
                assert_eq!(
                    state.satisfies(&task.goal_pos, &task.goal_neg),
                    encoded.is_goal(&sas)
                );
                for (i, op) in task.operators.iter().enumerate() {
                    assert_eq!(state.applicable(op), encoded.is_applicable(i, &sas));
                    if state.applicable(op) {
                        let successor = state.apply(op);
                        assert_eq!(encode_state(&successor), encoded.apply(i, &sas));
                        next.push(successor);
                    }
                }
            }
            layer = next;
        }

        assert_ne!(layer.len(), 0, "no path of three steps");
    }
}
