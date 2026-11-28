//! Lifted planning agrees with the grounder: the same applicable actions, by name, in every
//! state along random walks, and the same goal test.
//!
//! The grounder is the oracle. Each walk step compares the sorted names of the lifted
//! successors with the names of the grounded operators applicable in the matching grounded
//! state, then applies one action, chosen by a seeded generator, in both.

use miniplan::ground::ground;
use miniplan::lifted::{LiftedAction, LiftedState, LiftedTask, lift};
use miniplan::pddl_io::load_combined_str_named;
use miniplan::task::{State, Task};
use proptest::prelude::*;

use crate::plan_validity::{graph_case, ground_case, prop_case};

/// Steps per random walk.
const WALK_STEPS: usize = 25;

/// The example problems the lifted translation supports: file, problem name.
const EXAMPLES: [(&str, Option<&str>); 12] = [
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
