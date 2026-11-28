//! Lifted planning agrees with the grounder: the same applicable actions, by name, in every
//! state along random walks, and the same goal test.
//!
//! The grounder is the oracle. Each walk step compares the sorted names of the lifted
//! successors with the names of the grounded operators applicable in the matching grounded
//! state, then applies one action, chosen by a seeded generator, in both.

use miniplan::ground::ground;
use miniplan::heuristic::{HAdd, HMax};
use miniplan::lifted::{LiftedAction, LiftedState, LiftedTask, lift};
use miniplan::pddl_io::load_combined_str_named;
use miniplan::plan::Plan;
use miniplan::search::{
    Heuristic, LiftedAlgorithm, LiftedHeuristic, LiftedPlanner, LiftedSearch, LiftedWidth,
    SearchLimits, SearchOutcome, WidthAlgorithm,
};
use miniplan::task::{State, Task};
use proptest::prelude::*;

use crate::plan_validity::{cheapest_cost, graph_case, ground_case, prop_case};

/// Steps per random walk.
const WALK_STEPS: usize = 25;

/// The example problems the lifted translation supports: file, problem name.
const EXAMPLES: [(&str, Option<&str>); 13] = [
    ("gripper.pddl", None),
    ("gripper-small.pddl", None),
    ("blocksworld.pddl", None),
    ("logistics.pddl", None),
    ("ferry.pddl", None),
    ("rovers-small.pddl", None),
    ("grid.pddl", None),
    ("hanoi.pddl", None),
    ("n-puzzle-small.pddl", None),
    ("air-cargo.pddl", Some("air-cargo-p1")),
    ("air-cargo.pddl", Some("air-cargo-p3")),
    ("eight-puzzle.pddl", Some("eight-puzzle-scrambled")),
    ("warehouse-small.pddl", None),
];

/// The briefcase world: a domain constant, `(not (= ?m ?l))` and upper-case object names in
/// the problem.
const BRIEFCASE: &str = "
(define (domain briefcase-world)
    (:requirements :strips :equality :typing)
    (:types location physob)
    (:constants B - physob)
    (:predicates (at ?x - physob ?y - location) (in ?x - physob))
    (:action mov-B
        :parameters (?m ?l - location)
        :precondition (and (at B ?m) (not (= ?m ?l)))
        :effect (and (at B ?l) (not (at B ?m))))
    (:action put-in
        :parameters (?x - physob ?l - location)
        :precondition (and (at ?x ?l) (at B ?l))
        :effect (in ?x))
    (:action take-out
        :parameters (?x - physob ?l - location)
        :precondition (and (in ?x) (at B ?l))
        :effect (not (in ?x))))
(define (problem get-paid) (:domain briefcase-world)
    (:objects home office - location p d - physob)
    (:init (at B home) (at P home) (at D home) (in P))
    (:goal (and (at B office) (at D home) (at P home))))
";

/// Both views of one problem.
struct Pair {
    /// The grounded task, the oracle.
    grounded: Task,
    /// The lifted task under test.
    lifted: LiftedTask,
}

/// Grounds and lifts `problem` of the combined source `src`.
fn pair(src: &str, problem: Option<&str>) -> Pair {
    let (domain, problem) = load_combined_str_named(src, None, problem).expect("source parses");

    Pair {
        grounded: ground(&domain, &problem).expect("grounds"),
        lifted: lift(&domain, &problem).expect("lifts"),
    }
}

/// The lifted actions applicable in `state` with their names, sorted by name.
fn lifted_successors(task: &LiftedTask, state: &LiftedState) -> Vec<(String, LiftedAction)> {
    let mut actions = Vec::new();
    task.for_each_applicable(state, |action, _| {
        actions.push((task.action_name(&action), action));
    });
    actions.sort_by(|a, b| a.0.cmp(&b.0));
    actions
}

/// The names of the grounded operators applicable in `state`, sorted.
fn grounded_successors(task: &Task, state: &State) -> Vec<String> {
    let mut names: Vec<String> = task
        .operators
        .iter()
        .filter(|op| state.applicable(op))
        .map(|op| op.name.clone())
        .collect();
    names.sort();
    names
}

/// Compares the lifted h^add, h^max and h^FF of `lifted` with the grounded ones of
/// `grounded`.
///
/// h^add and h^max must be equal, both infinite (`None` lifted) exactly when the goal is
/// relaxed-unreachable. h^FF only has to agree on reachability: the grounded h^FF skips
/// unreachable goal facts and is always finite, and relaxed plans may differ in ties.
fn heuristics_agree(pair: &Pair, grounded: &State, lifted: &LiftedState) -> Result<(), String> {
    for (name, ground_h, lifted_h) in [
        ("hadd", &HAdd as &dyn Heuristic, LiftedHeuristic::HAdd),
        ("hmax", &HMax, LiftedHeuristic::HMax),
    ] {
        let expected = ground_h.estimate(&pair.grounded, grounded);
        let actual = lifted_h.estimate(&pair.lifted, lifted);
        let agree = match actual {
            None => !expected.is_finite(),
            Some(v) => expected.is_finite() && (expected.0 - f64::from(v)).abs() < 1e-9,
        };

        if !agree {
            return Err(format!("{name}: grounded {expected:?}, lifted {actual:?}"));
        }
    }

    let reachable = HAdd.estimate(&pair.grounded, grounded).is_finite();
    let hff = LiftedHeuristic::HFF.estimate(&pair.lifted, lifted);
    if hff.is_some() != reachable {
        return Err(format!(
            "hff: lifted {hff:?}, goal relaxed-reachable: {reachable}"
        ));
    }

    Ok(())
}

/// A small deterministic generator (`SplitMix64`), so walks are reproducible.
fn next_random(seed: &mut u64) -> u64 {
    *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *seed;
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Walks `steps` random steps through both views of `pair` from their initial states,
/// returning the first disagreement.
fn walk(pair: &Pair, steps: usize, mut seed: u64) -> Result<(), String> {
    let mut grounded = pair.grounded.init.clone();
    let mut lifted = pair.lifted.init.clone();

    for step in 0..steps {
        let lifted_succ = lifted_successors(&pair.lifted, &lifted);
        let names: Vec<&str> = lifted_succ.iter().map(|(n, _)| n.as_str()).collect();
        let expected = grounded_successors(&pair.grounded, &grounded);
        if names != expected {
            return Err(format!(
                "step {step}: lifted {names:?}\n grounded {expected:?}"
            ));
        }

        heuristics_agree(pair, &grounded, &lifted).map_err(|e| format!("step {step}: {e}"))?;

        let goal = grounded.satisfies(&pair.grounded.goal_pos, &pair.grounded.goal_neg);
        if pair.lifted.is_goal(&lifted) != goal {
            return Err(format!("step {step}: goal test differs (grounded: {goal})"));
        }

        if lifted_succ.is_empty() {
            return Ok(());
        }

        let pick =
            usize::try_from(next_random(&mut seed) % lifted_succ.len() as u64).expect("index fits");
        let (name, action) = &lifted_succ[pick];
        let op = pair
            .grounded
            .operators
            .iter()
            .find(|op| &op.name == name && grounded.applicable(op))
            .expect("the grounded operator of the same name applies");

        grounded = grounded.apply(op);
        lifted = pair.lifted.apply(&lifted, action);
    }

    Ok(())
}

/// Reads an example problem.
fn example(file: &str) -> String {
    let path = format!("{}/../../examples/pddl/{file}", env!("CARGO_MANIFEST_DIR"));

    std::fs::read_to_string(&path).expect("example exists")
}

/// On every supported example, lifted and grounded successors agree along random walks.
#[test]
fn lifted_successors_match_grounded_on_examples() {
    for (file, problem) in EXAMPLES {
        let pair = pair(&example(file), problem);
        for seed in 0..5 {
            if let Err(err) = walk(&pair, WALK_STEPS, seed) {
                panic!("{file} {problem:?} seed {seed}: {err}");
            }
        }
    }
}

/// Constants, inequality and the problem's upper-case names agree with the grounder.
#[test]
fn lifted_successors_match_grounded_on_briefcase() {
    let pair = pair(BRIEFCASE, None);
    for seed in 0..10 {
        walk(&pair, WALK_STEPS, seed).unwrap_or_else(|err| panic!("seed {seed}: {err}"));
    }
}

/// Lifting rejects what it does not support instead of misreading it.
#[test]
fn lift_rejects_derived_and_numeric_examples() {
    for file in ["hanoi-derived.pddl", "zombies-survivors.pddl"] {
        let (domain, problem) =
            load_combined_str_named(&example(file), None, None).expect("example parses");
        assert!(lift(&domain, &problem).is_err(), "{file}");
    }
}

proptest! {
    /// On graph walks, lifted and grounded successors agree.
    #[test]
    fn lifted_successors_match_grounded_on_graph_walks(case in graph_case(), seed in any::<u64>()) {
        let grounded = ground_case(&case);
        let (domain, problem) =
            load_combined_str_named(&case.to_pddl(), None, None).expect("generated PDDL parses");
        let pair = Pair { grounded, lifted: lift(&domain, &problem).expect("lifts") };
        prop_assert_eq!(walk(&pair, 10, seed), Ok(()));
    }

    /// On propositional tasks with negative preconditions and costs, lifted and grounded
    /// successors agree.
    #[test]
    fn lifted_successors_match_grounded_on_propositional_tasks(
        case in prop_case(),
        seed in any::<u64>(),
    ) {
        let pair = pair(&case.to_pddl(), None);
        prop_assert_eq!(walk(&pair, 10, seed), Ok(()));
    }
}

/// The lifted planners under test, with whether each is complete and whether it promises
/// cheapest plans.
fn lifted_planners() -> Vec<(Box<dyn LiftedPlanner>, bool, bool)> {
    vec![
        (
            Box::new(LiftedSearch::new(
                LiftedAlgorithm::Bfs,
                LiftedHeuristic::Zero,
            )),
            true,
            false,
        ),
        (
            Box::new(LiftedSearch::new(
                LiftedAlgorithm::Gbfs,
                LiftedHeuristic::HFF,
            )),
            true,
            false,
        ),
        (
            Box::new(LiftedSearch::new(
                LiftedAlgorithm::Gbfs,
                LiftedHeuristic::GoalCount,
            )),
            true,
            false,
        ),
        (
            Box::new(LiftedSearch::new(
                LiftedAlgorithm::Astar,
                LiftedHeuristic::HMax,
            )),
            true,
            true,
        ),
        (
            Box::new(LiftedSearch::new(
                LiftedAlgorithm::Astar,
                LiftedHeuristic::Zero,
            )),
            true,
            true,
        ),
        (
            Box::new(LiftedWidth::new(WidthAlgorithm::Bfws, 2)),
            true,
            false,
        ),
        (
            Box::new(LiftedWidth::new(WidthAlgorithm::Iw, 1)),
            false,
            false,
        ),
        (
            Box::new(LiftedWidth::new(WidthAlgorithm::Siw, 2)),
            false,
            false,
        ),
    ]
}

/// Whether `plan` reaches the goal of `task` when its steps are executed by name.
fn plan_reaches_goal_by_name(task: &Task, plan: &Plan) -> bool {
    let mut state = task.init.clone();
    for step in &plan.steps {
        let Some(op) = task
            .operators
            .iter()
            .find(|op| op.name == step.op_name && state.applicable(op))
        else {
            return false;
        };

        state = state.apply(op);
    }

    state.satisfies(&task.goal_pos, &task.goal_neg)
}

/// Checks every lifted planner on `pair` against the oracle's cheapest cost `cheapest`
/// (`None` for unsolvable).
fn check_lifted_planners(pair: &Pair, cheapest: Option<f64>) -> Result<(), TestCaseError> {
    for (mut planner, complete, optimal) in lifted_planners() {
        let name = planner.name().to_owned();
        let outcome = planner
            .solve(&pair.lifted, &SearchLimits::default())
            .expect("lifted planner accepts the task");

        match outcome {
            SearchOutcome::Plan(plan, stats) => {
                prop_assert!(cheapest.is_some(), "{} planned an unsolvable task", name);
                prop_assert!(
                    plan_reaches_goal_by_name(&pair.grounded, &plan),
                    "{} invalid plan {}",
                    name,
                    plan
                );
                prop_assert_eq!(stats.plan_length, plan.len());
                prop_assert!(plan.steps.iter().all(|s| s.op_id.is_none()));
                if optimal {
                    let best = cheapest.expect("checked above");
                    prop_assert!(
                        (plan.cost - best).abs() < 1e-9,
                        "{} cost {} > {}",
                        name,
                        plan.cost,
                        best
                    );
                }
            }
            SearchOutcome::Unsolvable(_) => {
                prop_assert!(complete, "incomplete {} claimed unsolvability", name);
                prop_assert!(cheapest.is_none(), "{} gave up on a solvable task", name);
            }
            SearchOutcome::NoPlanFound(_) => prop_assert!(!complete, "complete {} gave up", name),
            other => prop_assert!(false, "{} returned {:?}", name, other),
        }
    }

    Ok(())
}

proptest! {
    /// On graph walks every lifted planner returns valid plans, the complete ones agree with
    /// the oracle on solvability, and the optimal ones find shortest plans.
    #[test]
    fn lifted_planners_agree_with_oracle_on_graph_walks(case in graph_case()) {
        let grounded = ground_case(&case);
        let (domain, problem) =
            load_combined_str_named(&case.to_pddl(), None, None).expect("generated PDDL parses");
        let pair = Pair { grounded, lifted: lift(&domain, &problem).expect("lifts") };
        #[expect(clippy::cast_precision_loss, reason = "generated plans are short")]
        let shortest = case.shortest_path_len().map(|len| len as f64);
        check_lifted_planners(&pair, shortest)?;
    }

    /// On propositional tasks with negative preconditions and costs, likewise, with the
    /// cheapest cost as the optimality oracle.
    #[test]
    fn lifted_planners_agree_with_oracle_on_propositional_tasks(case in prop_case()) {
        let pair = pair(&case.to_pddl(), None);
        #[expect(clippy::cast_precision_loss, reason = "generated costs are tiny")]
        let cheapest = cheapest_cost(&pair.grounded).map(|cost| cost as f64);
        check_lifted_planners(&pair, cheapest)?;
    }
}

/// Every complete lifted planner solves the small bundled examples with a valid plan.
#[test]
fn lifted_planners_solve_examples() {
    for (file, problem) in [
        ("gripper-small.pddl", None),
        ("blocksworld.pddl", None),
        ("logistics.pddl", None),
        ("ferry.pddl", None),
        ("grid.pddl", None),
        ("air-cargo.pddl", Some("air-cargo-p1")),
        ("warehouse-small.pddl", None),
    ] {
        let pair = pair(&example(file), problem);
        for (mut planner, complete, _) in lifted_planners() {
            if !complete || planner.name() == "lifted-bfs" || planner.name() == "lifted-astar" {
                continue;
            }

            let outcome = planner
                .solve(&pair.lifted, &SearchLimits::default())
                .expect("lifted planner accepts the task");
            let SearchOutcome::Plan(plan, _) = outcome else {
                panic!("{} on {file}: {outcome:?}", planner.name());
            };
            assert!(
                plan_reaches_goal_by_name(&pair.grounded, &plan),
                "{} on {file}",
                planner.name()
            );
        }
    }
}

/// A node budget stops lifted search with `LimitReached`, for both engines.
#[test]
fn lifted_planners_respect_the_node_budget() {
    let pair = pair(&example("gripper.pddl"), None);
    let limits = SearchLimits {
        node_budget: Some(3),
        ..SearchLimits::default()
    };

    for (mut planner, _, _) in lifted_planners() {
        let outcome = planner
            .solve(&pair.lifted, &limits)
            .expect("accepts the task");
        assert!(
            matches!(outcome, SearchOutcome::LimitReached(_)),
            "{}: {outcome:?}",
            planner.name()
        );
    }
}
