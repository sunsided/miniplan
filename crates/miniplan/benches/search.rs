//! Search benchmarks on the bundled example problems.
//!
//! Grounding happens once per problem outside the measured loop, so the numbers cover search
//! only, except for the scaled logistics group, which measures the whole pipeline (grounding
//! or lifting plus search) through [`Solver::solve_pddl`] to show what lifting saves. The
//! grounded baseline there uses the naive grounder, which enumerates every typed binding.
//! Run with `task bench`.

use std::fmt::Write as _;
use std::hint::black_box;
use std::path::PathBuf;

use criterion::Criterion;
use miniplan::ground::ground;
use miniplan::heuristic::{HFF, HMax, HZero};
use miniplan::lifted::{LiftedTask, lift};
use miniplan::pddl_io::{load_combined_str, load_files_named};
use miniplan::search::{
    Astar, Bae, Bfs, BiDij, Gbfs, LiftedAlgorithm, LiftedHeuristic, LiftedPlanner, LiftedSearch,
    LiftedWidth, Nbs, Planner, PlannerChoice, PlannerKind, Pop, PopRanking, SearchLimits,
    SearchOutcome, Solver, WidthAlgorithm,
};
use miniplan::task::Task;

/// Runs every benchmark in this file with criterion's command-line flags.
fn main() {
    let mut criterion = Criterion::default().configure_from_args();

    bench_gripper(&mut criterion);
    bench_blocksworld(&mut criterion);
    bench_air_cargo(&mut criterion);
    bench_lifted_gripper(&mut criterion);
    bench_scaled_logistics(&mut criterion);
    criterion.final_summary();
}

/// Gripper-4: blind, optimal heuristic, bidirectional and plan-space searches on a small
/// task.
fn bench_gripper(criterion: &mut Criterion) {
    let task = load_example("gripper.pddl", None);

    bench_planner(criterion, "gripper/bfs", &task, Bfs::new);
    bench_planner(criterion, "gripper/astar-hff", &task, || {
        Astar::new(Box::new(HFF))
    });
    bench_planner(criterion, "gripper/astar-hmax", &task, || {
        Astar::new(Box::new(HMax))
    });
    bench_planner(criterion, "gripper/bidij", &task, BiDij::new);
    bench_planner(criterion, "gripper/nbs-hmax", &task, || {
        Nbs::new(Box::new(HMax))
    });
    bench_planner(criterion, "gripper/bae-hmax", &task, || {
        Bae::new(Box::new(HMax))
    });
    bench_planner(criterion, "gripper/pop-hadd", &task, || {
        Pop::new(PopRanking::HAdd)
    });
}

/// Blocksworld-4: A* with hFF on a deeper search space.
fn bench_blocksworld(criterion: &mut Criterion) {
    let task = load_example("blocksworld.pddl", None);

    bench_planner(criterion, "blocksworld/astar-hff", &task, || {
        Astar::new(Box::new(HFF))
    });
}

/// Air Cargo P3: greedy best-first search and the bidirectional searches on the largest
/// example.
fn bench_air_cargo(criterion: &mut Criterion) {
    let task = load_example("air-cargo.pddl", Some("air-cargo-p3"));

    bench_planner(criterion, "air-cargo-p3/gbfs-hff", &task, || {
        Gbfs::new(Box::new(HFF))
    });
    bench_planner(criterion, "air-cargo-p3/bidij", &task, BiDij::new);
    bench_planner(criterion, "air-cargo-p3/nbs-zero", &task, || {
        Nbs::new(Box::new(HZero))
    });
    bench_planner(criterion, "air-cargo-p3/bae-zero", &task, || {
        Bae::new(Box::new(HZero))
    });
}

/// Gripper-4 with the lifted planners, for comparison with the grounded gripper group.
fn bench_lifted_gripper(criterion: &mut Criterion) {
    let task = lift_example("gripper.pddl");

    bench_lifted_planner(criterion, "gripper/lifted-gbfs-hff", &task, || {
        LiftedSearch::new(LiftedAlgorithm::Gbfs, LiftedHeuristic::HFF)
    });
    bench_lifted_planner(criterion, "gripper/lifted-astar-hmax", &task, || {
        LiftedSearch::new(LiftedAlgorithm::Astar, LiftedHeuristic::HMax)
    });
    bench_lifted_planner(criterion, "gripper/lifted-bfws", &task, || {
        LiftedWidth::new(WidthAlgorithm::Bfws, 2)
    });
}

/// A generated logistics task with 3 cities of 4 locations and 6 packages, solved end to end
/// (grounding or lifting included) by grounded GBFS and the lifted planners.
fn bench_scaled_logistics(criterion: &mut Criterion) {
    let (domain, problem) = load_combined_str(&scaled_logistics(3, 4, 6)).expect("task parses");
    let solver = Solver::new();
    let limits = SearchLimits::default();

    for (name, kind, heuristic) in [
        ("logistics-3-4-6/gbfs-hadd", PlannerKind::Gbfs, "hadd"),
        (
            "logistics-3-4-6/lifted-gbfs-hadd",
            PlannerKind::LiftedGbfs,
            "hadd",
        ),
        (
            "logistics-3-4-6/lifted-bfws",
            PlannerKind::LiftedBfws,
            "hadd",
        ),
    ] {
        let mut choice = PlannerChoice::new(kind);
        choice
            .config
            .opts
            .insert("heuristic".to_owned(), heuristic.to_owned());

        criterion.bench_function(name, |bencher| {
            bencher.iter(|| {
                let outcome = solver
                    .solve_pddl(black_box(&domain), &problem, &choice, &limits)
                    .expect("search runs");
                assert!(
                    matches!(outcome, SearchOutcome::Plan(..)),
                    "{name}: no plan"
                );
                outcome
            });
        });
    }
}

/// The bundled logistics domain with `cities` cities of `locations` locations each, one truck
/// per city and `packages` packages, each to be moved within its city.
fn scaled_logistics(cities: usize, locations: usize, packages: usize) -> String {
    let source = std::fs::read_to_string(example_path("logistics.pddl")).expect("example loads");
    let domain = &source[..source.find("(define (problem").expect("has a problem")];

    let mut objects = String::new();
    let mut init = String::new();
    let mut goal = String::new();
    for c in 0..cities {
        for l in 0..locations {
            let _ = write!(objects, " l{c}-{l} - location");
            let _ = write!(init, " (loc-at l{c}-{l} c{c})");
        }

        let _ = write!(objects, " c{c} - city t{c} - truck");
        let _ = write!(init, " (at t{c} l{c}-0)");
    }

    for p in 0..packages {
        let c = p % cities;
        let _ = write!(objects, " p{p} - package");
        let _ = write!(init, " (at p{p} l{c}-0)");
        let _ = write!(goal, " (at p{p} l{c}-{})", 1 + p % (locations - 1));
    }

    format!(
        "{domain}(define (problem scaled) (:domain logistics) (:objects{objects}) \
         (:init{init}) (:goal (and{goal})))"
    )
}

/// Benchmarks one full `solve` call per iteration with a lifted planner fresh from
/// `make_planner`.
///
/// # Panics
///
/// Panics when the planner does not find a plan.
fn bench_lifted_planner<P: LiftedPlanner>(
    criterion: &mut Criterion,
    name: &str,
    task: &LiftedTask,
    make_planner: impl Fn() -> P,
) {
    let limits = SearchLimits::default();

    criterion.bench_function(name, |bencher| {
        bencher.iter(|| {
            let outcome = make_planner()
                .solve(black_box(task), &limits)
                .expect("search runs");
            assert!(
                matches!(outcome, SearchOutcome::Plan(..)),
                "{name}: no plan"
            );
            outcome
        });
    });
}

/// Benchmarks one full `solve` call per iteration with a planner fresh from `make_planner`.
///
/// # Panics
///
/// Panics when the planner does not find a plan, since every example is solvable.
fn bench_planner<P: Planner>(
    criterion: &mut Criterion,
    name: &str,
    task: &Task,
    make_planner: impl Fn() -> P,
) {
    let limits = SearchLimits::default();

    criterion.bench_function(name, |bencher| {
        bencher.iter(|| {
            let outcome = make_planner()
                .solve(black_box(task), &limits)
                .expect("search runs");
            assert!(
                matches!(outcome, SearchOutcome::Plan(..)),
                "{name}: no plan"
            );
            outcome
        });
    });
}

/// Loads and grounds `examples/pddl/<file>`, picking `problem` when the file has several.
///
/// # Panics
///
/// Panics when the bundled example fails to load or ground.
fn load_example(file: &str, problem: Option<&str>) -> Task {
    let (domain, problem) =
        load_files_named(&[example_path(file)], None, problem).expect("example loads");

    ground(&domain, &problem).expect("example grounds")
}

/// Loads and lifts `examples/pddl/<file>`.
///
/// # Panics
///
/// Panics when the bundled example fails to load or lift.
fn lift_example(file: &str) -> LiftedTask {
    let (domain, problem) =
        load_files_named(&[example_path(file)], None, None).expect("example loads");

    lift(&domain, &problem).expect("example lifts")
}

/// The path of `examples/pddl/<file>`.
fn example_path(file: &str) -> PathBuf {
    [
        env!("CARGO_MANIFEST_DIR"),
        "..",
        "..",
        "examples",
        "pddl",
        file,
    ]
    .iter()
    .collect()
}
