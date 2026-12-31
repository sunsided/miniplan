//! Tests for the planner registry, [`Solver`] and the planner/heuristic name plumbing.

use std::collections::HashSet;

use miniplan::error::MiniplanError;
use miniplan::ground::ground;
use miniplan::pddl_io::load_combined_str;
use miniplan::search::{
    HValue, PlannerChoice, PlannerConfig, PlannerKind, Registry, SearchLimits, SearchOutcome,
    Solver,
};
use miniplan::task::Task;

/// Every built-in grounded planner kind.
const KINDS: [PlannerKind; 11] = [
    PlannerKind::Bfs,
    PlannerKind::Astar,
    PlannerKind::Gbfs,
    PlannerKind::BibfsUc,
    PlannerKind::BiDij,
    PlannerKind::Nbs,
    PlannerKind::Bae,
    PlannerKind::Symbolic,
    PlannerKind::Decoupled,
    PlannerKind::Portfolio,
    PlannerKind::Pop,
];

/// Every built-in lifted planner kind.
const LIFTED_KINDS: [PlannerKind; 6] = [
    PlannerKind::LiftedBfs,
    PlannerKind::LiftedGbfs,
    PlannerKind::LiftedAstar,
    PlannerKind::LiftedIw,
    PlannerKind::LiftedSiw,
    PlannerKind::LiftedBfws,
];

/// Every built-in planner kind, grounded and lifted.
fn all_kinds() -> impl Iterator<Item = PlannerKind> {
    KINDS.into_iter().chain(LIFTED_KINDS)
}

/// Every valid value of the `heuristic` option.
const HEURISTIC_OPTIONS: [&str; 6] = ["hadd", "hmax", "hff", "blind", "goal-count", "zero"];

/// The planner kinds that take a forward heuristic from the `heuristic` option.
const HEURISTIC_KINDS: [PlannerKind; 4] = [
    PlannerKind::Astar,
    PlannerKind::Gbfs,
    PlannerKind::Nbs,
    PlannerKind::Bae,
];

/// The gripper example: large enough that heuristics change the number of expansions.
const GRIPPER: &str = include_str!("../../../../examples/pddl/gripper.pddl");

/// A two-step task: walk `a -> b -> c`. Every planner must find the 2-step plan.
const WALK: &str = "
(define (domain walk)
    (:requirements :strips)
    (:predicates (at-a) (at-b) (at-c))
    (:action ab :parameters () :precondition (at-a) :effect (and (at-b) (not (at-a))))
    (:action bc :parameters () :precondition (at-b) :effect (and (at-c) (not (at-b)))))
(define (problem walk-1) (:domain walk) (:init (at-a)) (:goal (at-c)))
";

/// Grounds [`WALK`].
fn walk_task() -> Task {
    let (domain, problem) = load_combined_str(WALK).expect("fixture parses");

    ground(&domain, &problem).expect("fixture grounds")
}

/// Solves `task` with `choice` and returns the plan length.
///
/// # Panics
///
/// Panics when the solver errors or finds no plan.
fn plan_len(solver: &Solver, task: &Task, choice: &PlannerChoice) -> usize {
    match solver
        .solve_task(task, choice, &SearchLimits::default())
        .expect("solve runs")
    {
        SearchOutcome::Plan(plan, stats) => {
            assert_eq!(stats.plan_length, plan.len(), "stats agree with the plan");
            plan.len()
        }
        other => panic!("{} found no plan: {other:?}", choice.kind),
    }
}

/// `Display`, `name()` and `FromStr` agree for every planner kind.
#[test]
fn planner_kind_names_round_trip() {
    for kind in all_kinds() {
        assert_eq!(kind.to_string(), kind.name());
        assert_eq!(kind.name().parse::<PlannerKind>(), Ok(kind));
        assert_eq!(kind.is_lifted(), LIFTED_KINDS.contains(&kind), "{kind}");
    }
}

/// Unknown planner names are rejected with the list of valid names.
#[test]
fn unknown_planner_kind_lists_valid_names() {
    let err = "dfs"
        .parse::<PlannerKind>()
        .expect_err("dfs is not a planner");

    assert!(err.contains("unknown planner: dfs"), "{err}");
    for kind in all_kinds() {
        assert!(err.contains(kind.name()), "{err} lacks {}", kind.name());
    }
}

/// The built-in registry lists exactly the planner kinds, and every listed heuristic builds.
#[test]
fn builtin_registry_lists_all_planners_and_heuristics() {
    let registry = Registry::with_builtins();
    let planners: HashSet<&str> = registry.planners().map(|p| p.name).collect();
    let expected: HashSet<&str> = KINDS.iter().map(PlannerKind::name).collect();
    let lifted: HashSet<&str> = registry.lifted_planners().map(|p| p.name).collect();
    let expected_lifted: HashSet<&str> = LIFTED_KINDS.iter().map(PlannerKind::name).collect();

    assert_eq!(planners, expected);
    assert_eq!(lifted, expected_lifted);

    let task = walk_task();
    for name in registry.heuristics() {
        let mut config = PlannerConfig::default();
        config.opts.insert("heuristic".to_owned(), name.to_owned());
        let mut astar = registry
            .build_planner("astar", &config)
            .expect("listed heuristic builds");
        let outcome = astar
            .solve(&task, &SearchLimits::default())
            .expect("solves");
        assert!(matches!(outcome, SearchOutcome::Plan(..)), "{name}");
    }
}

/// Unknown names fail with the matching error variant.
#[test]
fn registry_rejects_unknown_names() {
    let registry = Registry::with_builtins();
    let config = PlannerConfig::default();

    assert!(matches!(
        registry.build_planner("dfs", &config),
        Err(MiniplanError::InvalidPlanner(name)) if name == "dfs"
    ));
    let mut magic = PlannerConfig::default();
    magic
        .opts
        .insert("heuristic".to_owned(), "h-magic".to_owned());
    assert!(matches!(
        registry.build_planner("astar", &magic),
        Err(MiniplanError::InvalidHeuristic(name)) if name == "h-magic"
    ));
    assert!(matches!(
        registry.build_lifted_planner("bfs", &config),
        Err(MiniplanError::InvalidPlanner(name)) if name == "bfs"
    ));
    assert!(matches!(
        registry.build_planner("lifted-bfs", &config),
        Err(MiniplanError::InvalidPlanner(name)) if name == "lifted-bfs"
    ));
}

/// Every planner, grounded or lifted, solves the 2-step walk through
/// [`Solver::solve_pddl`], with every valid `heuristic` option.
#[test]
fn solve_pddl_dispatches_every_planner_kind() {
    let solver = Solver::new();
    let (domain, problem) = load_combined_str(WALK).expect("fixture parses");

    for kind in all_kinds() {
        for option in HEURISTIC_OPTIONS {
            let mut choice = PlannerChoice::new(kind);
            choice
                .config
                .opts
                .insert("heuristic".to_owned(), option.to_owned());

            let outcome = solver
                .solve_pddl(&domain, &problem, &choice, &SearchLimits::default())
                .expect("solve runs");
            let SearchOutcome::Plan(plan, stats) = outcome else {
                panic!("{kind} with {option} found no plan: {outcome:?}");
            };
            assert_eq!(plan.len(), 2, "{kind} with {option}");
            assert_eq!(stats.plan_length, 2, "{kind} with {option}");
        }
    }
}

/// The width planners take a `width` option of 1 or 2 and reject anything else.
#[test]
fn width_planners_check_the_width_option() {
    let registry = Registry::with_builtins();

    for kind in [
        PlannerKind::LiftedIw,
        PlannerKind::LiftedSiw,
        PlannerKind::LiftedBfws,
    ] {
        for (width, ok) in [("1", true), ("2", true), ("3", false)] {
            let mut config = PlannerConfig::default();
            config.opts.insert("width".to_owned(), width.to_owned());
            let built = registry.build_lifted_planner(kind.name(), &config);
            assert_eq!(built.is_ok(), ok, "{kind} width {width}");
        }
    }
}

/// Every planner built through the solver finds the optimal 2-step plan, with every
/// valid `heuristic` option.
#[test]
fn solver_solves_with_every_planner_and_heuristic_option() {
    let solver = Solver::new();
    let task = walk_task();

    for kind in KINDS {
        let mut choice = PlannerChoice::new(kind);
        assert_eq!(plan_len(&solver, &task, &choice), 2, "{kind}");

        for option in HEURISTIC_OPTIONS {
            choice
                .config
                .opts
                .insert("heuristic".to_owned(), option.to_owned());
            assert_eq!(plan_len(&solver, &task, &choice), 2, "{kind} with {option}");
        }
    }
}

/// Heuristic planners, and `pop` with its rankings, reject an unknown `heuristic` option
/// instead of falling back.
#[test]
fn heuristic_planners_reject_unknown_heuristic() {
    let registry = Registry::with_builtins();
    let mut config = PlannerConfig::default();
    config
        .opts
        .insert("heuristic".to_owned(), "no-such".to_owned());

    for kind in HEURISTIC_KINDS.into_iter().chain([PlannerKind::Pop]) {
        assert!(
            matches!(
                registry.build_planner(kind.name(), &config),
                Err(MiniplanError::InvalidHeuristic(ref name)) if name == "no-such"
            ),
            "{kind}"
        );
    }

    for kind in [PlannerKind::LiftedGbfs, PlannerKind::LiftedAstar] {
        assert!(
            matches!(
                registry.build_lifted_planner(kind.name(), &config),
                Err(MiniplanError::InvalidHeuristic(ref name)) if name == "no-such"
            ),
            "{kind}"
        );
    }
}

/// Heuristic planners search with the chosen heuristic: `zero` expands a different number
/// of nodes than the default hFF on gripper, and A* with the admissible `hmax` finds the
/// optimal 11-step plan.
#[test]
fn heuristic_planners_use_chosen_heuristic() {
    let (domain, problem) = load_combined_str(GRIPPER).expect("gripper parses");
    let task = ground(&domain, &problem).expect("gripper grounds");
    let solver = Solver::new();

    let solve = |kind: PlannerKind, heuristic: &str| {
        let mut choice = PlannerChoice::new(kind);
        choice
            .config
            .opts
            .insert("heuristic".to_owned(), heuristic.to_owned());
        match solver.solve_task(&task, &choice, &SearchLimits::default()) {
            Ok(SearchOutcome::Plan(_, stats)) => stats,
            other => panic!("{kind} with {heuristic} found no plan: {other:?}"),
        }
    };

    for kind in HEURISTIC_KINDS {
        assert_ne!(
            solve(kind, "zero").nodes_expanded,
            solve(kind, "hff").nodes_expanded,
            "{kind}"
        );
    }

    let astar_hmax = solve(PlannerKind::Astar, "hmax");
    assert!((astar_hmax.plan_cost - 11.0).abs() < 1e-9, "{astar_hmax:?}");
}

/// Every planner proves a relaxed-unreachable goal unsolvable without walking through the
/// 2^20 states of the switches it does not need.
#[test]
fn dead_ends_do_not_exhaust_the_state_space() {
    let switches: Vec<String> = (0..20).map(|i| format!("s{i}")).collect();
    let init: Vec<String> = switches.iter().map(|s| format!("(off {s})")).collect();
    let source = format!(
        "(define (domain d) (:requirements :strips) (:predicates (on ?s) (off ?s) (never))
           (:action flip :parameters (?s) :precondition (off ?s) :effect (on ?s)))
         (define (problem p) (:domain d) (:objects {switches}) (:init {init}) (:goal (never)))",
        switches = switches.join(" "),
        init = init.join(" "),
    );
    let (domain, problem) = load_combined_str(&source).expect("source parses");
    let task = ground(&domain, &problem).expect("task grounds");
    let limits = SearchLimits {
        node_budget: Some(100),
        ..SearchLimits::default()
    };

    // BFS has no estimate and no backward side, so it cannot tell.
    for kind in KINDS.into_iter().filter(|kind| *kind != PlannerKind::Bfs) {
        let outcome = Solver::new()
            .solve_task(&task, &PlannerChoice::new(kind), &limits)
            .expect("solve runs");
        assert!(
            matches!(outcome, SearchOutcome::Unsolvable(_)),
            "{kind}: {outcome:?}"
        );
    }
}

/// Every built planner has a name and a description.
#[test]
fn built_planners_describe_themselves() {
    let registry = Registry::with_builtins();

    for kind in KINDS {
        let planner = registry
            .build_planner(kind.name(), &PlannerConfig::default())
            .expect("built-in planner builds");
        assert_ne!(planner.name(), "", "{kind}");
        assert_ne!(planner.describe(), "", "{kind}");
    }

    for kind in LIFTED_KINDS {
        let planner = registry
            .build_lifted_planner(kind.name(), &PlannerConfig::default())
            .expect("built-in lifted planner builds");
        assert_eq!(planner.name(), kind.name());
        assert_ne!(planner.describe(), "", "{kind}");
    }
}

/// `HValue` compares and hashes by its `f64`, and infinity is not finite.
#[test]
fn hvalue_compares_and_hashes_by_value() {
    let one = HValue(1.0);

    assert_eq!(one, HValue(1.0));
    assert!(one < HValue(2.0));
    assert!(one.is_finite());
    assert!(!HValue::INFINITY.is_finite());
    assert!(one < HValue::INFINITY);

    assert_eq!(hash_of(HValue(1.0)), hash_of(HValue(1.0)));
    assert_ne!(hash_of(HValue(1.0)), hash_of(HValue(2.0)));
}

/// Hashes `value` with a fixed-key [`DefaultHasher`](std::hash::DefaultHasher).
fn hash_of(value: HValue) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};

    BuildHasherDefault::<DefaultHasher>::default().hash_one(value)
}

/// Every planner, grounded and lifted, stops with `LimitReached` once the process uses more
/// memory than `memory_mb`. A test process always uses more than 1 MiB, so the first check
/// trips.
#[test]
fn every_planner_respects_the_memory_limit() {
    let solver = Solver::new();
    let (domain, problem) = load_combined_str(GRIPPER).expect("gripper parses");
    let limits = SearchLimits {
        memory_mb: Some(1),
        ..SearchLimits::default()
    };

    for kind in all_kinds() {
        let outcome = solver
            .solve_pddl(&domain, &problem, &PlannerChoice::new(kind), &limits)
            .expect("solve runs");
        assert!(
            matches!(outcome, SearchOutcome::LimitReached(_)),
            "{kind}: {outcome:?}"
        );
    }
}

/// A memory limit far above what the search needs changes nothing.
#[test]
fn generous_memory_limit_does_not_stop_the_search() {
    let solver = Solver::new();
    let task = walk_task();
    let limits = SearchLimits {
        memory_mb: Some(1 << 20),
        ..SearchLimits::default()
    };

    for kind in KINDS {
        let outcome = solver
            .solve_task(&task, &PlannerChoice::new(kind), &limits)
            .expect("solve runs");
        assert!(
            matches!(outcome, SearchOutcome::Plan(..)),
            "{kind}: {outcome:?}"
        );
    }
}

/// An action that adds and deletes the same atom.
const FLICKER: &str = "
(define (domain flicker)
    (:requirements :strips)
    (:predicates (lit))
    (:action flicker :parameters () :effect (and (lit) (not (lit)))))
(define (problem flicker-1) (:domain flicker) (:init) (:goal (lit)))
";

/// Every planner applies deletes before adds, as PDDL does: an action that adds and deletes
/// `lit` makes it true, so it alone solves the task. Before, deletes won and every planner
/// called this task unsolvable.
#[test]
fn every_planner_lets_adds_win_over_deletes() {
    let solver = Solver::new();
    let (domain, problem) = load_combined_str(FLICKER).expect("fixture parses");

    for kind in all_kinds() {
        let outcome = solver
            .solve_pddl(
                &domain,
                &problem,
                &PlannerChoice::new(kind),
                &SearchLimits::default(),
            )
            .expect("solve runs");
        let SearchOutcome::Plan(plan, _) = outcome else {
            panic!("{kind}: {outcome:?}");
        };
        assert_eq!(plan.len(), 1, "{kind}");
    }
}

/// A goal `(not p)` with an action that deletes and re-adds `p` (so leaves it true) and one
/// that really removes it.
const READD: &str = "
(define (domain readd)
    (:requirements :strips :negative-preconditions)
    (:predicates (p) (s))
    (:action readd :parameters () :precondition (p) :effect (and (p) (s) (not (p))))
    (:action remove :parameters () :precondition (p) :effect (not (p))))
(define (problem readd-1) (:domain readd) (:init (p)) (:goal (not (p))))
";

/// Every planner, including the bidirectional ones that regress the goal, ends with the
/// action that removes `p`: the one that deletes and re-adds it leaves `p` true.
#[test]
fn every_planner_ignores_deletes_that_are_added_back() {
    let solver = Solver::new();
    let (domain, problem) = load_combined_str(READD).expect("fixture parses");

    for kind in all_kinds() {
        let outcome = solver
            .solve_pddl(
                &domain,
                &problem,
                &PlannerChoice::new(kind),
                &SearchLimits::default(),
            )
            .expect("solve runs");
        let SearchOutcome::Plan(plan, _) = outcome else {
            panic!("{kind}: {outcome:?}");
        };
        assert_eq!(
            plan.steps.last().map(|s| s.op_name.as_str()),
            Some("remove"),
            "{kind}: {plan}"
        );
    }
}
