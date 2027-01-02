//! Small hand-written tasks and shared checks for the planner unit tests.

use std::time::Duration;

use rustc_hash::FxHashMap;

use crate::heuristic::HZero;
use crate::plan::Plan;
use crate::search::{Astar, Planner, SearchLimits, SearchOutcome, SearchStats};
use crate::task::{Fact, FactId, OpId, Operator, State, Task, TaskMeta, TypeHierarchy};

/// Number of fact slots in the states built by [`make_op`]. Large enough for every test task.
const OP_STATE_SIZE: usize = 10;

/// A state of `size` facts with exactly the facts in `bits` set.
pub(super) fn state_of(bits: &[usize], size: usize) -> State {
    let mut state = State::new(size);
    for &b in bits {
        state.0.set(b, true);
    }

    state
}

/// A task over `num_facts` nullary facts `f0`, `f1`, … with the given initial facts,
/// positive and negative goal facts, and operators.
pub(super) fn make_test_task(
    num_facts: usize,
    init_bits: &[usize],
    goal_pos_bits: &[usize],
    goal_neg_bits: &[usize],
    operators: Vec<Operator>,
) -> Task {
    let mut facts = Vec::new();
    let mut fact_index = FxHashMap::default();
    for i in 0..num_facts {
        let fact = Fact {
            predicate: format!("f{i}"),
            args: vec![],
        };
        fact_index.insert(fact.clone(), FactId(i));
        facts.push(fact);
    }

    Task {
        facts,
        fact_index,
        operators,
        axioms: vec![],
        fluents: vec![],
        comparisons: vec![],
        metric: crate::task::Metric::default(),
        init: state_of(init_bits, num_facts),
        goal_pos: state_of(goal_pos_bits, num_facts),
        goal_neg: state_of(goal_neg_bits, num_facts),
        objects: vec![],
        types: TypeHierarchy::new(),
        metadata: TaskMeta {
            domain_name: "test".to_string(),
            problem_name: "test".to_string(),
            requirements: vec![],
        },
    }
}

/// A STRIPS operator with the given id, name, precondition, effect and cost, without
/// conditional effects.
pub(super) fn make_op(
    id: usize,
    name: &str,
    pre_pos: &[usize],
    pre_neg: &[usize],
    add: &[usize],
    del: &[usize],
    cost: u32,
) -> Operator {
    Operator {
        id: OpId(id),
        name: name.to_string(),
        pre_pos: state_of(pre_pos, OP_STATE_SIZE),
        pre_neg: state_of(pre_neg, OP_STATE_SIZE),
        add: state_of(add, OP_STATE_SIZE),
        del: state_of(del, OP_STATE_SIZE),
        conditional: vec![],
        numeric: vec![],
        cost,
    }
}

/// Unwraps a [`SearchOutcome::Plan`].
///
/// # Panics
///
/// Panics if `outcome` is not a plan.
pub(super) fn expect_plan(outcome: SearchOutcome) -> (Plan, SearchStats) {
    let SearchOutcome::Plan(plan, stats) = outcome else {
        panic!("expected a plan, got {outcome:?}");
    };

    (plan, stats)
}

/// Checks that `planner` ends without an answer when the time, node or memory budget is used
/// up, and finds the plan without limits.
///
/// # Panics
///
/// Panics if it does not, or if `planner` rejects the task.
pub(super) fn check_limits(planner: &mut dyn Planner) {
    let ops = vec![
        make_op(0, "first", &[0], &[], &[1], &[0], 1),
        make_op(1, "second", &[1], &[], &[2], &[1], 1),
    ];
    let task = make_test_task(10, &[0], &[2], &[], ops);
    let none = SearchLimits::default();
    let limits = [
        SearchLimits {
            time_budget: Some(Duration::ZERO),
            ..none.clone()
        },
        SearchLimits {
            node_budget: Some(0),
            ..none.clone()
        },
        SearchLimits {
            memory_mb: Some(0),
            ..none.clone()
        },
    ];

    for limits in limits {
        let outcome = planner.solve(&task, &limits).expect("supported");
        assert!(
            matches!(outcome, SearchOutcome::LimitReached(_)),
            "{limits:?}: {outcome:?}"
        );
    }

    let outcome = planner.solve(&task, &none).expect("supported");
    assert!(matches!(outcome, SearchOutcome::Plan(plan, _) if plan.len() == 2));
}

/// Checks that `planner` finds a valid plan for `task` of the same cost as blind A*, or
/// agrees that there is none.
///
/// # Panics
///
/// Panics if it does not, or if a planner rejects the task.
pub(super) fn check_against_blind_search(planner: &mut dyn Planner, task: &Task) {
    let limits = SearchLimits::default();
    let blind = Astar::new(Box::new(HZero))
        .solve(task, &limits)
        .expect("supported");
    let outcome = planner.solve(task, &limits).expect("supported");

    match (blind, outcome) {
        (SearchOutcome::Unsolvable(_), SearchOutcome::Unsolvable(_)) => {}
        (SearchOutcome::Plan(cheapest, _), SearchOutcome::Plan(plan, _)) => {
            assert_eq!(cheapest.cost.to_bits(), plan.cost.to_bits());
            let mut state = task.init.clone();
            for step in &plan.steps {
                let op = &task.operators[step.op_id.expect("grounded").0];
                assert!(state.applicable(op));
                state = task.successor(&state, op);
            }
            assert!(state.satisfies(&task.goal_pos, &task.goal_neg));
        }
        (blind, outcome) => panic!("{blind:?} but {outcome:?}"),
    }
}
