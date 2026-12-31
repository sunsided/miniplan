//! Random grounded tasks for property tests, with negative preconditions, conditional effects
//! and free operators.

use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use rustc_hash::FxHashMap;

use crate::task::{CondEffect, Fact, OpId, Operator, State, Task, TaskMeta, TypeHierarchy};

/// Number of facts in the generated tasks.
const FACTS: usize = 6;

/// Strategy for a state with at most `max` facts.
fn facts(max: usize) -> impl Strategy<Value = State> {
    btree_set(0..FACTS, 0..=max).prop_map(|facts| {
        let mut state = State::new(FACTS);
        state.0.extend(facts);

        state
    })
}

/// Strategy for an operator with up to one conditional effect and a cost from 0 to 5.
fn operator() -> impl Strategy<Value = Operator> {
    let conditional =
        (facts(1), facts(1), facts(2), facts(2)).prop_map(|(cond_pos, cond_neg, add, del)| {
            CondEffect {
                cond_pos,
                cond_neg,
                add,
                del,
            }
        });

    (
        (facts(2), facts(1)),
        (facts(1), facts(2)),
        vec(conditional, 0..=1),
        0..=5u32,
    )
        .prop_map(
            |((pre_pos, pre_neg), (add, del), conditional, cost)| Operator {
                id: OpId(0),
                name: "op".into(),
                pre_pos,
                pre_neg,
                add,
                del,
                conditional,
                cost,
            },
        )
}

/// Strategy for a task with up to six operators.
pub(crate) fn random_task() -> impl Strategy<Value = Task> {
    let goal = (facts(3), facts(1));
    (vec(operator(), 0..=6), facts(3), goal).prop_map(
        |(mut operators, init, (goal_pos, goal_neg))| {
            for (index, op) in operators.iter_mut().enumerate() {
                op.id = OpId(index);
            }

            let facts = (0..FACTS).map(|fact| Fact {
                predicate: format!("f{fact}"),
                args: vec![],
            });

            Task {
                facts: facts.collect(),
                fact_index: FxHashMap::default(),
                operators,
                init,
                goal_pos,
                goal_neg,
                objects: vec![],
                types: TypeHierarchy::new(),
                metadata: TaskMeta {
                    domain_name: "test".into(),
                    problem_name: "test".into(),
                    requirements: vec![],
                },
            }
        },
    )
}
