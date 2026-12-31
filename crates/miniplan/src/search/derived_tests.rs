//! Property tests of the planners on tasks with derived facts.

use proptest::prelude::*;

use crate::error::MiniplanError;
use crate::ground::ground;
use crate::heuristic::HZero;
use crate::heuristic::{HAdd, HFF, HLmCut, HMax, HScp};
use crate::pddl_io::load_combined_str;
use crate::proof::{prove_lower_bound, prove_unsolvable};
use crate::random_task::random_task_with_axioms;
use crate::search::test_support::check_against_blind_search;
use crate::search::{
    Astar, Bae, BiDij, BibfsUc, Decoupled, Gbfs, Heuristic, Nbs, Planner, Pop, PopRanking,
    Portfolio, SearchLimits, SearchOutcome, Symbolic,
};
use crate::task::Task;

proptest! {
    /// Every optimal planner that accepts derived facts finds a plan as cheap as blind A*.
    #[test]
    fn optimal_planners_agree_with_blind_search(task in random_task_with_axioms()) {
        let heuristics: [Box<dyn Heuristic>; 3] = [Box::new(HMax), Box::new(HLmCut), Box::new(HScp)];
        for heuristic in heuristics {
            check_against_blind_search(&mut Astar::new(heuristic), &task);
        }
        check_against_blind_search(&mut Decoupled, &task);
        check_against_blind_search(&mut Portfolio, &task);
    }

    /// Greedy search finds a plan exactly if there is one: no heuristic mistakes a state for a
    /// dead end.
    #[test]
    fn heuristics_find_no_false_dead_ends(task in random_task_with_axioms()) {
        let limits = SearchLimits::default();
        let blind = Astar::new(Box::new(HZero)).solve(&task, &limits).expect("supported");
        let solvable = matches!(blind, SearchOutcome::Plan(..));

        for heuristic in [Box::new(HFF) as Box<dyn Heuristic>, Box::new(HAdd)] {
            let outcome = Gbfs::new(heuristic).solve(&task, &limits).expect("supported");
            prop_assert_eq!(matches!(outcome, SearchOutcome::Plan(..)), solvable);
        }
    }

    /// Planners that work backwards from the goal and proofs reject the task.
    #[test]
    fn backward_planners_reject_axioms(mut task in random_task_with_axioms()) {
        for op in &mut task.operators {
            op.conditional.clear();
        }

        let planners: [Box<dyn Planner>; 5] = [
            Box::new(BiDij::new()),
            Box::new(BibfsUc::new()),
            Box::new(Nbs::new(Box::new(HMax))),
            Box::new(Bae::new(Box::new(HMax))),
            Box::new(Pop::new(PopRanking::HAdd)),
        ];
        for mut planner in planners {
            let result = planner.solve(&task, &SearchLimits::default());
            prop_assert!(matches!(result, Err(MiniplanError::Unsupported(_))), "{}", planner.name());
        }

        let limits = SearchLimits::default();
        for proof in [prove_lower_bound(&task, 1, &limits), prove_unsolvable(&task, &limits)] {
            prop_assert!(matches!(proof, Err(MiniplanError::Unsupported(_))));
        }
    }
}

/// A task whose goal is the derived fact `(p)`, which holds once `go` has added `(a)`.
fn derived_goal() -> Task {
    let (domain, problem) = load_combined_str(
        "(define (domain d) (:requirements :strips :derived-predicates) (:predicates (a))
           (:derived (p) (a))
           (:action go :parameters () :precondition () :effect (a)))
         (define (problem q) (:domain d) (:init) (:goal (p)))",
    )
    .expect("parses");

    ground(&domain, &problem).expect("grounds")
}

/// Symbolic search rejects derived facts. The random tasks do not show this reliably, since
/// axioms that never fire are dropped before the search.
#[test]
fn symbolic_search_rejects_axioms() {
    let result = Symbolic.solve(&derived_goal(), &SearchLimits::default());

    assert!(matches!(result, Err(MiniplanError::Unsupported(_))));
}

/// A derived fact that no axiom supports is false in a successor, even if the operator adds it.
#[test]
fn successor_overwrites_derived_facts() {
    let task = derived_goal();
    let derived = task.axioms[0].head;
    let mut op = task.operators[0].clone();
    std::mem::swap(&mut op.add, &mut op.del);
    op.add.set(derived, true);

    assert!(task.init.apply(&op).contains(derived));
    assert!(!task.successor(&task.init, &op).contains(derived));
}
