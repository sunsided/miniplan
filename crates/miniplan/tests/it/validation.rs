//! Checks plans for the bundled examples with [`pddl_validate`], an independent validator.
//!
//! The other plan checks replay plans on the grounded task, so a grounding mistake passes
//! them. The validator reads the PDDL itself.

use std::fs;
use std::path::Path;
use std::time::Duration;

use miniplan::error::MiniplanError;
use miniplan::pddl_io::{Domain, PddlFile, Problem, load_combined_str_named};
use miniplan::plan::Plan;
use miniplan::search::{PlannerChoice, PlannerConfig, SearchLimits, SearchOutcome, Solver};
use pddl::Parser;
use pddl_validate::Validator;

/// Checks `plan` with the independent validator: its steps, the goal and, if the problem has a
/// metric, its cost.
///
/// # Errors
///
/// Returns what is wrong with the plan, or why the validator cannot judge it.
pub(crate) fn validate(domain: &Domain, problem: &Problem, plan: &Plan) -> Result<(), String> {
    let steps: Vec<String> = plan
        .steps
        .iter()
        .map(|step| {
            let words = step.op_name.replace(['(', ','], " ").replace(')', "");
            format!("({words})")
        })
        .collect();
    let validator = Validator::new(domain, problem).map_err(|error| error.to_string())?;
    let report = validator.validate_text(&steps.join("\n"));

    if let Some(violation) = report.violation() {
        return Err(violation.advice());
    }
    if let Some(unsupported) = report.unsupported() {
        return Err(unsupported.to_string());
    }

    match report.metric() {
        Some(metric) if (metric.value - plan.cost).abs() > 1e-6 => {
            Err(format!("cost {} should be {}", plan.cost, metric.value))
        }
        _ => Ok(()),
    }
}

/// Every plan a planner finds for an example within a small budget is valid.
///
/// Skips the `warehouse` and `-large` examples, whose expansions are slow in a debug build.
#[test]
fn example_plans_pass_the_independent_validator() {
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/pddl");
    let limits = SearchLimits {
        node_budget: Some(300),
        time_budget: Some(Duration::from_millis(500)),
        ..SearchLimits::default()
    };
    let solver = Solver::new();
    let mut checked = 0;

    for entry in fs::read_dir(examples).expect("examples exist") {
        let path = entry.expect("example is readable").path();
        let name = path.to_string_lossy();
        if name.contains("-large") || name.contains("warehouse") {
            continue;
        }

        let source = fs::read_to_string(&path).expect("example is readable");
        let problems = PddlFile::from_str(&source)
            .expect("example parses")
            .problems;

        for name in problems.iter().map(|problem| problem.name().to_string()) {
            let (domain, problem) =
                load_combined_str_named(&source, None, Some(&name)).expect("example loads");

            for planner in ["gbfs", "astar", "bidij", "pop", "lifted-gbfs"] {
                let choice = PlannerChoice {
                    kind: planner.parse().expect("planner exists"),
                    config: PlannerConfig::default(),
                };
                match solver.solve_pddl(&domain, &problem, &choice, &limits) {
                    Ok(SearchOutcome::Plan(plan, _)) => {
                        let verdict = validate(&domain, &problem, &plan);
                        assert_eq!(verdict, Ok(()), "{planner} on {name}:\n{plan}");
                        checked += 1;
                    }
                    Ok(_)
                    | Err(
                        MiniplanError::Unsupported(_)
                        | MiniplanError::UnsupportedConditionalEffects
                        | MiniplanError::Ground(_),
                    ) => {}
                    Err(error) => panic!("{planner} on {name}: {error}"),
                }
            }
        }
    }

    assert!(checked >= 30, "only {checked} plans were found");
}
