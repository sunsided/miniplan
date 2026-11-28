//! Solves the bundled Air Cargo P2 problem with the partial-order planner and prints the
//! plan as parallel layers: every step of a layer can run at the same time, because the
//! plan's partial order puts no constraint between them.
//!
//! Three cargo planes each load, fly and unload their own cargo, so the plan has three
//! independent chains and only three layers, although it has nine steps.
//!
//! Run with `cargo run -p miniplan --example partial_order`.

use miniplan::ground::ground;
use miniplan::pddl_io::load_combined_str_named;
use miniplan::plan::Plan;
use miniplan::search::{Planner, Pop, PopRanking, SearchLimits, SearchOutcome};

/// The bundled air cargo domain and problems.
const AIR_CARGO: &str = include_str!("../../../examples/pddl/air-cargo.pddl");

/// Solves Air Cargo P2 with POP and prints the steps, the ordering constraints and the layers.
fn main() {
    let (domain, problem) =
        load_combined_str_named(AIR_CARGO, None, Some("air-cargo-p2")).expect("example parses");
    let task = ground(&domain, &problem).expect("example grounds");

    let outcome = Pop::new(PopRanking::HAdd)
        .solve(&task, &SearchLimits::default())
        .expect("pop accepts the task");
    let SearchOutcome::Plan(plan, _) = outcome else {
        panic!("no plan found: {outcome:?}");
    };

    println!("One valid sequence ({} steps):", plan.len());
    print!("{plan}");

    println!();
    println!("Parallel layers (steps in a layer have no ordering between them):");
    for (depth, layer) in layers(&plan).iter().enumerate() {
        let names: Vec<&str> = layer
            .iter()
            .map(|&i| plan.steps[i].op_name.as_str())
            .collect();
        println!("  {}: {}", depth + 1, names.join("  |  "));
    }
}

/// Groups the step indices of `plan` by their depth in the partial order: a step's layer is
/// one past the deepest step that must run before it.
///
/// One pass over the pairs suffices because of two invariants of
/// [`PartialOrder::before`](miniplan::plan::PartialOrder::before): every pair `(i, j)` has
/// `i < j`, and the pairs are sorted ascending. By the time a pair `(i, j)` is read, every
/// pair `(k, i)` has `k < i` and so came earlier, so `depth[i]` is already final. The
/// transitive reduction loses nothing here: an implied pair `(i, j)` adds no depth that
/// the path through the intermediate steps does not already give.
fn layers(plan: &Plan) -> Vec<Vec<usize>> {
    let before = plan
        .partial_order
        .as_ref()
        .map_or(&[][..], |order| order.before.as_slice());
    let mut depth = vec![0usize; plan.len()];
    for &(earlier, later) in before {
        depth[later] = depth[later].max(depth[earlier] + 1);
    }

    let mut layers = vec![Vec::new(); depth.iter().max().map_or(0, |d| d + 1)];
    for (step, &d) in depth.iter().enumerate() {
        layers[d].push(step);
    }

    layers
}
