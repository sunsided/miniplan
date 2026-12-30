//! Checks plans with [`pddl_validate`], which shares no grounding or search code with
//! miniplan and so does not share its bugs.

use std::path::Path;

use anyhow::{Context, Result, bail};
use miniplan::pddl_io::{Domain, Problem};
use miniplan::plan::Plan;
use pddl_validate::{Report, ValidationStatus, Validator};

use crate::plan_writer::ipc_text;

/// Largest difference between a plan's cost and its validated metric that counts as equal.
/// Costs are whole numbers, so this only absorbs rounding.
const COST_TOLERANCE: f64 = 1e-6;

/// Validates the plan file at `plan_path` and prints the verdict. Returns whether the plan is
/// valid.
///
/// # Errors
///
/// Returns an error when the plan cannot be read, or the errors of [`validate_text`].
pub fn validate_file(domain: &Domain, problem: &Problem, plan_path: &Path) -> Result<bool> {
    let text = std::fs::read_to_string(plan_path)
        .with_context(|| format!("Failed to read plan file {}", plan_path.display()))?;
    let report = validate_text(domain, problem, &text)?;

    if let Some(violation) = report.violation() {
        println!("Plan is invalid: {}", violation.advice());
        return Ok(false);
    }

    println!("Plan is valid.");
    if let Some(metric) = report.metric() {
        println!("Metric: {}", metric.value);
    }

    Ok(true)
}

/// Checks a `plan` miniplan found: every step, the goal and, if the problem has a `:metric`,
/// the cost.
///
/// # Errors
///
/// Returns an error when the plan is invalid or its cost is wrong, either of which is a bug
/// in miniplan, or the errors of [`validate_text`].
pub fn check_found_plan(domain: &Domain, problem: &Problem, plan: &Plan) -> Result<()> {
    let report = validate_text(domain, problem, &ipc_text(plan))?;
    if let Some(violation) = report.violation() {
        bail!(
            "miniplan found an invalid plan, please report this bug: {}",
            violation.advice()
        );
    }

    if let Some(metric) = report.metric()
        && (metric.value - plan.cost).abs() > COST_TOLERANCE
    {
        bail!(
            "miniplan reported cost {} for a plan of cost {}, please report this bug",
            plan.cost,
            metric.value
        );
    }

    Ok(())
}

/// Validates the plan in `text`, one `(name arg1 arg2)` per line.
///
/// # Errors
///
/// Returns an error when the validator rejects the domain or problem, or does not support a
/// construct they use, so that it can neither accept nor reject the plan.
fn validate_text(domain: &Domain, problem: &Problem, text: &str) -> Result<Report> {
    let validator = Validator::new(domain, problem)
        .map_err(|error| anyhow::anyhow!("the validator rejects the task: {error}"))?;
    let report = validator.validate_text(text);

    if report.status() == ValidationStatus::Unsupported {
        let construct = report
            .unsupported()
            .map_or_else(String::new, |unsupported| format!(": {unsupported}"));
        bail!("the validator does not support this task{construct}");
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use miniplan::pddl_io::load_combined_str;
    use miniplan::plan::PlanStep;

    use super::*;

    /// One action `go` of cost 3 that reaches the goal.
    const TASK: &str = "(define (domain d) (:requirements :strips :action-costs)
          (:predicates (done)) (:functions (total-cost))
          (:action go :parameters () :effect (and (done) (increase (total-cost) 3))))
        (define (problem p) (:domain d) (:init (= (total-cost) 0)) (:goal (done))
          (:metric minimize (total-cost)))";

    /// The error of [`check_found_plan`] for the plan `steps` with `cost`, if any.
    fn check(steps: &[&str], cost: f64) -> Option<String> {
        let (domain, problem) = load_combined_str(TASK).expect("task parses");
        let mut plan = Plan::new();
        plan.cost = cost;
        plan.steps = steps
            .iter()
            .map(|&name| PlanStep {
                op_id: None,
                op_name: name.to_owned(),
            })
            .collect();

        check_found_plan(&domain, &problem, &plan)
            .err()
            .map(|error| error.to_string())
    }

    /// Only the plan that reaches the goal with its true cost passes.
    #[test]
    fn rejects_wrong_steps_and_wrong_costs() {
        assert_eq!(check(&["go"], 3.0), None);

        let wrong_cost = check(&["go"], 1.0).expect("cost 1 is wrong");
        assert!(wrong_cost.contains("reported cost 1"), "{wrong_cost}");

        let no_goal = check(&[], 0.0).expect("the empty plan misses the goal");
        assert!(no_goal.contains("invalid plan"), "{no_goal}");
    }
}
