//! Tests of the proofs on random tasks with negative preconditions, conditional effects and
//! free operators.

use std::path::Path;
use std::process::Command;

use proptest::collection::{btree_set, vec};
use proptest::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::*;
use crate::heuristic::HZero;
use crate::plan::Plan;
use crate::search::{Astar, Planner, SearchOutcome};
use crate::task::{CondEffect, Fact, OpId, Operator, State, TaskMeta, TypeHierarchy};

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
fn task() -> impl Strategy<Value = Task> {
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

/// A cheapest plan for `task`, found by blind search. `None` if there is no plan.
fn cheapest_plan(task: &Task) -> Option<Plan> {
    let outcome = Astar::new(Box::new(HZero)).solve(task, &SearchLimits::default());
    match outcome.expect("the search never fails") {
        SearchOutcome::Plan(plan, _) => Some(plan),
        SearchOutcome::Unsolvable(_) => None,
        other => panic!("unexpected outcome: {other:?}"),
    }
}

/// The operators of `plan`.
fn operators<'t>(task: &'t Task, plan: &'t Plan) -> impl Iterator<Item = &'t Operator> {
    let ids = plan.steps.iter().filter_map(|step| step.op_id);
    ids.map(|id| &task.operators[id.0])
}

/// The summed cost of `plan`.
fn cost(task: &Task, plan: &Plan) -> u64 {
    operators(task, plan).map(|op| u64::from(op.cost)).sum()
}

/// The variables that are true during the step from `state` at cost `spent` with `op`.
fn true_variables(state: &State, spent: u64, op: &Operator) -> FxHashSet<String> {
    let mut variables = FxHashSet::default();
    let next = (state.apply(op), spent + u64::from(op.cost));
    for (suffix, (state, cost)) in [("", (state.clone(), spent)), ("^", next)] {
        variables.extend(state.0.ones().map(|fact| format!("x{fact}{suffix}")));
        let digits = (0..u64::BITS).filter(|digit| cost >> digit & 1 == 1);
        variables.extend(digits.map(|digit| format!("c{digit}{suffix}")));
    }

    variables.insert(format!("t{}", op.id.0));
    variables.insert(format!("w{}", op.cost));
    for (number, effect) in op.conditional.iter().enumerate() {
        if state.satisfies(&effect.cond_pos, &effect.cond_neg) {
            variables.insert(format!("u{}_{number}", op.id.0));
        }
    }

    variables
}

/// Whether the constraint `line` of a formula holds if exactly `variables` are true.
fn holds(line: &str, variables: &FxHashSet<String>) -> bool {
    let is_true = |literal: &str| match literal.strip_prefix('~') {
        Some(variable) => !variables.contains(variable),
        None => variables.contains(literal),
    };
    let tokens = line.split(' ').filter(|token| !token.starts_with('@'));
    let mut tokens: Vec<&str> = tokens.collect();
    let arrow = tokens.iter().position(|token| token.ends_with("==>"));
    let condition = arrow.map(|arrow| {
        let is_equivalence = tokens[arrow] == "<==>";
        let condition = is_true(tokens[0]);
        tokens.drain(..=arrow);

        (condition, is_equivalence)
    });

    let [terms @ .., ">=", degree, ";"] = tokens.as_slice() else {
        panic!("not a constraint: {line}");
    };
    let number = |text: &str| text.parse::<u128>().expect("a number");
    let sum: u128 = terms
        .chunks(2)
        .filter(|term| is_true(term[1]))
        .map(|term| number(term[0]))
        .sum();
    let body = sum >= number(degree);

    match condition {
        None => body,
        Some((condition, true)) => condition == body,
        Some((condition, false)) => !condition || body,
    }
}

/// Runs `scripts/verify_proof.py` on `proof` with the checker that the environment variable
/// `VERIPB` names, or `veripb` without one. Returns its output if it rejects the proof.
fn verify(proof: &BoundProof) -> Result<(), String> {
    let directory = std::env::temp_dir().join(format!("miniplan-proof-{}", std::process::id()));
    std::fs::create_dir_all(&directory).expect("the directory can be created");
    let [formula, derivation] = ["claim.opb", "claim.pbp"].map(|name| directory.join(name));
    std::fs::write(&formula, &proof.formula).expect("the formula can be written");
    std::fs::write(&derivation, &proof.derivation).expect("the derivation can be written");

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/verify_proof.py");
    let checker = std::env::var("VERIPB").unwrap_or_else(|_| "veripb".into());
    let output = Command::new("python3")
        .arg(script)
        .args(["--veripb", &checker])
        .args([&formula, &derivation])
        .output()
        .expect("python3 runs");
    std::fs::remove_dir_all(&directory).expect("the directory can be removed");

    if output.status.success() {
        return Ok(());
    }

    let texts = [output.stdout, output.stderr].map(|t| String::from_utf8_lossy(&t).into_owned());
    Err(texts.concat())
}

proptest! {
    /// A bound has a proof if and only if no plan is cheaper.
    #[test]
    fn exactly_the_true_bounds_have_proofs(task in task()) {
        let limits = SearchLimits::default();
        let unsolvable = prove_unsolvable(&task, &limits).expect("no limits");
        let has_proof = |bound| {
            let proof = prove_lower_bound(&task, bound, &limits).expect("no limits");
            proof.is_some()
        };

        let plan = cheapest_plan(&task);
        prop_assert_eq!(unsolvable.is_some(), plan.is_none());
        if let Some(plan) = plan {
            let cost = cost(&task, &plan);
            prop_assert!(has_proof(cost));
            prop_assert!(!has_proof(cost + 1));
        } else {
            prop_assert!(has_proof(100));
        }
    }

    /// The part of the formula that describes the task allows every step of a real plan below
    /// the bound. If it did not, the formula could be contradictory although the bound is
    /// wrong, and the checker would not notice.
    #[test]
    fn the_task_part_allows_real_steps(task in task()) {
        let Some(plan) = cheapest_plan(&task) else {
            return Ok(());
        };
        let nothing = Invariant {
            bound: cost(&task, &plan) + 1,
            closed: vec![],
            barriers: vec![],
        };
        let (formula, _) = encoding::formula(&task, &nothing);
        let (_, rest) = formula.split_once("* section: task\n").expect("the part exists");
        let (part, _) = rest.split_once("* section").expect("another part follows");

        let (mut state, mut spent) = (task.init.clone(), 0);
        for op in operators(&task, &plan) {
            let variables = true_variables(&state, spent, op);
            for line in part.lines() {
                prop_assert!(holds(line, &variables), "{} with {:?}", line, variables);
            }

            state = state.apply(op);
            spent += u64::from(op.cost);
        }
    }

    /// `VeriPB` accepts the proofs for the cheapest cost and for unsolvable tasks.
    #[test]
    #[ignore = "needs VeriPB, see `task test:proof`"]
    fn veripb_accepts_the_proofs(task in task()) {
        let limits = SearchLimits::default();
        let proof = match cheapest_plan(&task) {
            Some(plan) => prove_lower_bound(&task, cost(&task, &plan), &limits),
            None => prove_unsolvable(&task, &limits),
        };
        let proof = proof.expect("no limits").expect("the claim is true");

        prop_assert_eq!(verify(&proof), Ok(()));
    }
}
