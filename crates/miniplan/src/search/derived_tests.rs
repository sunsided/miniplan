//! Property tests of the planners on tasks with derived facts.

use proptest::prelude::*;

use crate::error::MiniplanError;
use crate::heuristic::HZero;
use crate::heuristic::{HAdd, HFF, HLmCut, HMax, HScp};
use crate::random_task::random_task_with_axioms;
use crate::search::test_support::check_against_blind_search;
use crate::search::{
    Astar, Bae, BiDij, BibfsUc, Decoupled, Gbfs, Heuristic, Nbs, Planner, Pop, PopRanking,
    Portfolio, SearchLimits, SearchOutcome,
};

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

    /// Planners that work backwards from the goal reject the task.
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
    }
}
