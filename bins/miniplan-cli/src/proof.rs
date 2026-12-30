//! Writes proofs that a plan is optimal or that no plan exists, for the `VeriPB` checker.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use miniplan::ground::ground;
use miniplan::pddl_io::{Domain, Problem};
use miniplan::plan::Plan;
use miniplan::proof::{prove_lower_bound, prove_unsolvable};
use miniplan::search::SearchLimits;

/// Proves that no plan is cheaper than `plan`, or without a plan that none exists. Writes the
/// claim to `path` with `.opb` appended and the derivation to `path` with `.pbp` appended.
///
/// `limits` apply to the proof alone, not to the search before it.
///
/// # Errors
///
/// Returns an error when the claim is false, a limit is reached or a file cannot be written.
pub fn write_proof(
    domain: &Domain,
    problem: &Problem,
    plan: Option<&Plan>,
    limits: &SearchLimits,
    path: &Path,
) -> Result<()> {
    let task = ground(domain, problem).context("Failed to ground the task for the proof")?;
    let proof = match plan {
        Some(plan) => {
            let steps = plan.steps.iter().filter_map(|step| {
                let named = task.operators.iter().filter(|op| op.name == step.op_name);
                named.map(|op| u64::from(op.cost)).min()
            });
            prove_lower_bound(&task, steps.sum(), limits)
        }
        None => prove_unsolvable(&task, limits),
    };

    let Some(proof) = proof.context("Failed to prove the result")? else {
        bail!("no proof: a cheaper plan exists");
    };

    write_file(&with_suffix(path, ".opb"), &proof.formula)?;
    write_file(&with_suffix(path, ".pbp"), &proof.derivation)
}

/// `path` with `suffix` appended to the file name. Keeps any extension the name has.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);

    name.into()
}

/// Writes `text` to the file at `path`.
///
/// # Errors
///
/// Returns an error when the file cannot be written.
fn write_file(path: &Path, text: &str) -> Result<()> {
    std::fs::write(path, text).with_context(|| format!("Failed to write {}", path.display()))
}
