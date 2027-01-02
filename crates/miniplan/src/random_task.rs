//! Random grounded tasks for property tests, with negative preconditions, conditional effects
//! and free operators, and optionally derived facts.

use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use rustc_hash::FxHashMap;

use crate::task::{
    Axiom, CondEffect, Fact, FactId, OpId, Operator, State, Task, TaskMeta, TypeHierarchy,
};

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
                numeric: vec![],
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
                axioms: vec![],
                fluents: vec![],
                comparisons: vec![],
                metric: crate::task::Metric::default(),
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

/// The number of derived facts in [`random_task_with_axioms`]. They come after the others, and
/// fact `FACTS + i` is in layer `i / 2`.
const DERIVED: usize = 4;

/// Strategy for a task of [`random_task`] with derived facts that its operators and goal need,
/// and rules that depend on each other.
pub(crate) fn random_task_with_axioms() -> impl Strategy<Value = Task> {
    let needed = btree_set(0..DERIVED, 0..=2);
    (random_task(), vec(axiom(), 1..=8), vec(needed, 14)).prop_map(|(mut task, axioms, needed)| {
        task.axioms = axioms;
        task.axioms.sort_by_key(|axiom| axiom.layer);
        for derived in 0..DERIVED {
            let fact = Fact {
                predicate: format!("d{derived}"),
                args: vec![],
            };
            task.facts.push(fact);
        }

        let mut needed = needed.into_iter();
        let mut need = |state: &mut State| {
            state.0.grow(FACTS + DERIVED);
            for derived in needed.next().into_iter().flatten().take(1) {
                state.0.insert(FACTS + derived);
            }
        };
        need(&mut task.goal_pos);
        need(&mut task.goal_neg);
        for op in &mut task.operators {
            need(&mut op.pre_pos);
            need(&mut op.pre_neg);
            for cond in &mut op.conditional {
                need(&mut cond.cond_pos);
                need(&mut cond.cond_neg);
                cond.add.0.grow(FACTS + DERIVED);
                cond.del.0.grow(FACTS + DERIVED);
            }
            op.add.0.grow(FACTS + DERIVED);
            op.del.0.grow(FACTS + DERIVED);
        }

        let mut init = task.init.clone();
        init.0.grow(FACTS + DERIVED);
        task.derive(&mut init);
        task.init = init;

        task
    })
}

/// Strategy for an axiom of a random derived fact. It needs facts of its own layer or lower
/// ones, and rules out facts of lower layers.
fn axiom() -> impl Strategy<Value = Axiom> {
    (0..DERIVED).prop_flat_map(|derived| {
        let layer = derived / 2;
        let pos = btree_set(0..FACTS + 2 * (layer + 1), 0..=2);
        let neg = btree_set(0..FACTS + 2 * layer, 0..=1);
        (pos, neg).prop_map(move |(pos, neg)| {
            let state = |facts| {
                let mut state = State::new(FACTS + DERIVED);
                state.0.extend::<std::collections::BTreeSet<usize>>(facts);

                state
            };
            Axiom {
                head: FactId(FACTS + derived),
                pos: state(pos),
                neg: state(neg),
                layer,
            }
        })
    })
}
