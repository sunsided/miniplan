//! Successor generation: the operators applicable in a state, found without a test of every
//! operator.
//!
//! [`SuccessorIndex`] files each operator under one of its positive preconditions. Only the
//! operators filed under a fact that is true in the state can be applicable, so the forward
//! planners test those and skip the rest.

use crate::task::{Operator, State, Task};

/// The operators of a task, indexed by one positive precondition each.
///
/// The index covers every fact that a precondition can name, even one outside
/// [`Task::facts`]. A task built by hand can hold such an operator. It is then not
/// applicable, as with [`State::applicable`], and does not cause a panic.
pub(super) struct SuccessorIndex<'t> {
    /// All operators of the task, in task order.
    operators: &'t [Operator],
    /// Per fact index, the indices of the operators filed under that fact.
    by_fact: Vec<Vec<usize>>,
    /// Indices of the operators without a positive precondition. Every state tests them.
    unconditional: Vec<usize>,
}

impl<'t> SuccessorIndex<'t> {
    /// Files each operator of `task` under the positive precondition that the fewest
    /// operators share, which keeps the lists short.
    pub(super) fn new(task: &'t Task) -> Self {
        let num_facts = task
            .operators
            .iter()
            .map(|op| op.pre_pos.len())
            .max()
            .unwrap_or(0);
        let mut uses = vec![0usize; num_facts];
        for fact in task.operators.iter().flat_map(|op| op.pre_pos.0.ones()) {
            uses[fact] += 1;
        }

        let mut index = Self {
            operators: &task.operators,
            by_fact: vec![Vec::new(); num_facts],
            unconditional: Vec::new(),
        };
        for (i, op) in task.operators.iter().enumerate() {
            match op.pre_pos.0.ones().min_by_key(|&fact| uses[fact]) {
                Some(rarest) => index.by_fact[rarest].push(i),
                None => index.unconditional.push(i),
            }
        }

        index
    }

    /// The operators applicable in `state`, in task order.
    pub(super) fn applicable(&self, state: &State) -> impl Iterator<Item = &'t Operator> + use<'t> {
        let filed = state
            .0
            .ones()
            .filter_map(|fact| self.by_fact.get(fact))
            .flatten();
        let mut applicable: Vec<usize> = self
            .unconditional
            .iter()
            .chain(filed)
            .copied()
            .filter(|&i| state.applicable(&self.operators[i]))
            .collect();
        applicable.sort_unstable();

        let operators = self.operators;
        applicable.into_iter().map(move |i| &operators[i])
    }
}

#[cfg(test)]
mod tests {
    use proptest::collection::{btree_set, vec};
    use proptest::prelude::*;

    use super::*;
    use crate::search::test_support::{make_op, make_test_task, state_of};

    /// Number of facts in the generated tasks. The states of [`make_op`] hold this many.
    const FACTS: usize = 10;

    /// Strategy for the bits of a fact set with at most `max` facts.
    fn facts(max: usize) -> impl Strategy<Value = Vec<usize>> {
        btree_set(0..FACTS, 0..=max).prop_map(|set| set.into_iter().collect())
    }

    /// Regression: a precondition or a state fact outside the task's facts caused a panic.
    /// `beyond` needs fact 7 of a task with two facts, so no state of the task allows it.
    #[test]
    fn facts_outside_the_task_do_not_panic() {
        let within = make_op(0, "within", &[1], &[], &[], &[], 1);
        let beyond = make_op(1, "beyond", &[7], &[], &[], &[], 1);
        let applicable = |operators: Vec<Operator>, state: &State| {
            let task = make_test_task(2, &[], &[], &[], operators);
            let index = SuccessorIndex::new(&task);
            index
                .applicable(state)
                .map(|op| op.id.0)
                .collect::<Vec<_>>()
        };

        let task_state = state_of(&[0, 1], 2);
        assert_eq!(applicable(vec![within.clone(), beyond], &task_state), [0]);

        let larger_state = state_of(&[1, 15], 16);
        assert_eq!(applicable(vec![within], &larger_state), [0]);
        assert_eq!(applicable(vec![], &larger_state), [0usize; 0]);
    }

    proptest! {
        /// The index finds the same operators, in the same order, as a test of every
        /// operator, those without positive preconditions included.
        #[test]
        fn index_matches_linear_scan(
            preconditions in vec((facts(3), facts(2)), 0..30),
            state in facts(FACTS),
        ) {
            let operators = preconditions
                .iter()
                .enumerate()
                .map(|(i, (pos, neg))| make_op(i, "op", pos, neg, &[], &[], 1))
                .collect();
            let task = make_test_task(FACTS, &[], &[], &[], operators);
            let state = state_of(&state, FACTS);

            let indexed: Vec<_> = SuccessorIndex::new(&task)
                .applicable(&state)
                .map(|op| op.id)
                .collect();
            let scanned: Vec<_> = task
                .operators
                .iter()
                .filter(|op| state.applicable(op))
                .map(|op| op.id)
                .collect();

            prop_assert_eq!(indexed, scanned);
        }
    }
}
