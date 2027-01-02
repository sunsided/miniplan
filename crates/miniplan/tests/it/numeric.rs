//! Numeric fluents: random tasks against blind search and the plan validator, and one small
//! case per rule of the semantics.

use std::fmt::Write as _;

use miniplan::error::MiniplanError;
use miniplan::ground::ground;
use miniplan::heuristic::{HAdd, HFF, HLmCut, HMax, HScp, HZero};
use miniplan::pddl_io::load_combined_str;
use miniplan::plan::Plan;
use miniplan::proof::{prove_lower_bound, prove_unsolvable};
use miniplan::search::{Astar, Bfs, Gbfs, Heuristic, Planner, Portfolio, SearchLimits};
use miniplan::search::{
    Bae, BiDij, BibfsUc, Decoupled, Nbs, Pop, PopRanking, SearchOutcome, Symbolic,
};
use proptest::collection::vec;
use proptest::prelude::*;

use crate::validation::validate;

/// An effect on `(x)`, `(y)` or `(z)`. `(y)` and `(z)` can also be set from others.
fn effect() -> impl Strategy<Value = String> {
    let step = (prop::sample::select(vec!["increase", "decrease"]), 1..3)
        .prop_map(|(op, by)| format!("({op} (x) {by})"));
    let on_y = prop::sample::select(vec![
        "(increase (y) 1)",
        "(decrease (y) (step))",
        "(assign (y) (x))",
        "(scale-up (y) (- 1))",
        "(scale-down (y) (- 1))",
        "(increase (z) (* (x) 0.5))",
        "(assign (z) (- (y) (x)))",
        "(increase (unread) 1)",
    ]);

    prop_oneof![step, on_y.prop_map(str::to_owned)]
}

/// A condition on the fluents, the fact `(p)` or the derived facts `(high)` and `(low)`.
fn condition() -> impl Strategy<Value = String> {
    let compare = prop::sample::select(vec![">", "<", ">=", "<=", "="]);
    let side = prop::sample::select(vec!["(x)", "(y)", "(z)", "(+ (x) (y))", "(/ (y) (x))"]);
    let comparison =
        (compare, side, 0..6).prop_map(|(op, side, to)| format!("({op} {side} (- {to} 2))"));
    let fluents = prop::sample::select(vec!["(= (x) (y))", "(< (z) (x))"]);
    let fact = prop::sample::select(vec!["(p)", "(high)", "(low)"]).prop_map(str::to_owned);
    let literal = prop_oneof![6 => comparison, 2 => fact, 1 => fluents.prop_map(str::to_owned)];

    (literal, any::<bool>()).prop_map(|(literal, negated)| {
        if negated {
            format!("(not {literal})")
        } else {
            literal
        }
    })
}

/// A metric in which every action of [`source`] has a fixed cost.
fn metric() -> impl Strategy<Value = &'static str> {
    prop::sample::select(vec![
        "(total-cost)",
        "(total-time)",
        "(+ (* 2 (total-cost)) (total-time))",
        "(+ (* 0.25 (unread)) (/ (total-cost) 10) 7)",
    ])
}

/// A random task with few reachable states: every action keeps `(x)`, `(y)` and `(z)` small.
fn source() -> impl Strategy<Value = String> {
    let action = (
        vec(condition(), 0..2),
        effect(),
        effect(),
        any::<bool>(),
        0..4,
    );

    (
        vec(action, 1..5),
        vec(condition(), 1..3),
        0..3,
        0..3,
        metric(),
    )
        .prop_filter_map(
            "no goal has alternatives",
            |(actions, goal, x, y, metric)| {
                if goal.iter().any(|goal| goal.starts_with("(not (=")) {
                    return None;
                }

                let mut source = String::from(
                    "(define (domain d)
                   (:requirements :adl :numeric-fluents :derived-predicates :action-costs)
                   (:predicates (p))
                   (:functions (x) (y) (z) (step) (unread) (total-cost))
                   (:derived (high) (or (> (x) 2) (and (p) (>= (y) 1))))
                   (:derived (low) (and (not (high)) (< (y) 1)))",
                );
                for (i, (conditions, first, second, toggles, cost)) in actions.iter().enumerate() {
                    let conditions = conditions.join(" ");
                    let toggle = if *toggles { "(p)" } else { "(not (p))" };
                    write!(
                        source,
                        "(:action a{i} :parameters ()
                       :precondition (and (<= (x) 3) (>= (x) (- 1)) (<= (y) 3) (>= (y) (- 2))
                          (<= (z) 2) (>= (z) (- 2)) {conditions})
                       :effect (and {first} {second} {toggle} (increase (total-cost) {cost})))"
                    )
                    .expect("writing to a string cannot fail");
                }

                let goal = goal.join(" ");
                write!(
                    source,
                    ") (define (problem q) (:domain d)
                   (:init (= (x) {x}) (= (y) {y}) (= (z) 0) (= (step) 1) (= (unread) 3))
                   (:goal (and {goal})) (:metric minimize {metric}))"
                )
                .expect("writing to a string cannot fail");

                Some(source)
            },
        )
}

/// The plan for `source` by `planner`, checked with the validator, or `None` if there is none.
fn solve(source: &str, planner: &mut dyn Planner) -> Option<Plan> {
    let (domain, problem) = load_combined_str(source).expect("parses");
    let task = match ground(&domain, &problem) {
        Ok(task) => task,
        Err(MiniplanError::Ground(message)) if message.contains("unsatisfiable") => return None,
        Err(error) => panic!("{error}\n{source}"),
    };

    match planner
        .solve(&task, &SearchLimits::default())
        .expect("supported")
    {
        SearchOutcome::Plan(plan, _) => {
            if let Err(problem) = validate(&domain, &problem, &plan) {
                panic!("{problem}\n{plan:?}\n{source}");
            }

            Some(plan)
        }
        SearchOutcome::Unsolvable(_) => None,
        outcome => panic!("{outcome:?}"),
    }
}

proptest! {
    /// Every admissible heuristic leads to a plan as cheap as blind search finds, every
    /// planner finds a plan if there is one, and the validator accepts all of them.
    #[test]
    fn planners_agree_on_random_numeric_tasks(source in source()) {
        let blind = solve(&source, &mut Astar::new(Box::new(HZero)));
        let cost = blind.map(|plan| plan.cost);

        let admissible: [Box<dyn Heuristic>; 3] = [Box::new(HMax), Box::new(HLmCut), Box::new(HScp)];
        for heuristic in admissible {
            let name = heuristic.name().to_owned();
            let plan = solve(&source, &mut Astar::new(heuristic));
            prop_assert_eq!(plan.map(|plan| plan.cost), cost, "{}", name);
        }
        prop_assert_eq!(solve(&source, &mut Portfolio).map(|plan| plan.cost), cost);

        let mut others: [Box<dyn Planner>; 3] = [
            Box::new(Bfs::default()),
            Box::new(Gbfs::new(Box::new(HFF))),
            Box::new(Gbfs::new(Box::new(HAdd))),
        ];
        for planner in &mut others {
            prop_assert_eq!(solve(&source, planner.as_mut()).is_some(), cost.is_some());
        }
    }
}

/// The domain and problem with the given actions, `:init` and goal, over `(f)`, `(g)` and
/// `(h ?x)` for the objects `a` and `b`.
fn small(actions: &str, init: &str, goal: &str) -> String {
    format!(
        "(define (domain d) (:requirements :adl :numeric-fluents)
           (:predicates (done) (p)) (:functions (f) (g) (h ?x)) {actions})
         (define (problem q) (:domain d) (:objects a b) (:init {init}) (:goal {goal}))"
    )
}

/// The steps of a shortest plan, or `None` if there is none.
fn shortest(source: &str) -> Option<Vec<String>> {
    let plan = solve(source, &mut Bfs::default())?;

    Some(plan.steps.iter().map(|step| step.op_name.clone()).collect())
}

/// Several increases of one fluent add up, also those of a `forall`.
#[test]
fn increases_add_up() {
    let sum = "(:action go :parameters ()
                 :effect (and (increase (f) 1) (decrease (f) 3) (forall (?x) (increase (f) (h ?x)))))";
    let source = small(sum, "(= (f) 0) (= (h a) 4) (= (h b) 5)", "(= (f) 7)");
    assert_eq!(shortest(&source).map(|plan| plan.len()), Some(1));
}

/// All effects read the state before the action.
#[test]
fn effects_read_the_old_state() {
    let swap = "(:action swap :parameters () :effect (and (assign (f) (g)) (assign (g) (f))))";
    let source = small(swap, "(= (f) 1) (= (g) 2)", "(and (= (f) 2) (= (g) 1))");
    assert_eq!(shortest(&source).map(|plan| plan.len()), Some(1));
}

/// An action with contradicting effects on one fluent can never be applied.
#[test]
fn contradicting_effects_are_never_applicable() {
    let clash = "(:action go :parameters () :effect (and (assign (f) 1) (increase (f) 1) (done)))";
    assert_eq!(
        shortest(&small(clash, "(= (f) 0)", "(and (done) (>= (f) 0))")),
        None
    );
}

/// A comparison with an undefined side does not hold, and neither does its negation. An
/// assignment defines the fluent.
#[test]
fn undefined_fluents_satisfy_nothing() {
    let check = "(:action check :parameters () :precondition (> (f) 0) :effect (done))
                 (:action deny :parameters () :precondition (not (> (f) 0)) :effect (done))";
    assert_eq!(shortest(&small(check, "", "(done)")), None);

    let set = format!("{check} (:action set :parameters () :effect (assign (f) 1))");
    let plan = shortest(&small(&set, "", "(done)")).expect("solvable");
    assert_eq!(plan.len(), 2);

    let increase = "(:action go :parameters () :effect (and (increase (f) 1) (done)))";
    assert_eq!(
        shortest(&small(increase, "", "(and (done) (> (f) 0))")),
        None
    );
}

/// Dividing by 0 makes an action inapplicable in that state only.
#[test]
fn division_by_zero_blocks_the_action() {
    let divide = "(:action go :parameters () :effect (and (assign (f) (/ 6 (g))) (done)))
                  (:action inc :parameters () :effect (increase (g) 2))";
    let source = small(divide, "(= (f) 0) (= (g) 0)", "(and (done) (= (f) 3))");
    assert_eq!(shortest(&source).map(|plan| plan.len()), Some(2));
}

/// A `when` can depend on a comparison, but must not change a fluent that is read, and its
/// comparison must always be defined.
#[test]
fn numeric_conditions_of_when() {
    let fires =
        "(:action go :parameters () :effect (and (when (> (f) 1) (done)) (increase (f) 1)))";
    let source = small(fires, "(= (f) 0)", "(done)");
    assert_eq!(shortest(&source).map(|plan| plan.len()), Some(3));

    let error = |source: &str| {
        let (domain, problem) = load_combined_str(source).expect("parses");
        ground(&domain, &problem)
            .expect_err("is rejected")
            .to_string()
    };
    assert!(error(&small(fires, "", "(done)")).contains("can be undefined"));
    let changes = "(:action go :parameters () :effect (when (p) (increase (f) 1)))";
    assert!(error(&small(changes, "(= (f) 0)", "(> (f) 1)")).contains("inside `when`"));
    let unknown = "(:action go :parameters () :precondition (> (nope) 1) :effect (done))";
    assert!(error(&small(unknown, "", "(done)")).contains("undeclared numeric function `nope`"));
    let arity = "(:action go :parameters () :precondition (> (h) 1) :effect (done))";
    assert!(error(&small(arity, "", "(done)")).contains("takes 1 arguments"));
}

/// The cost of the best plan for the problem with `actions`, `init` and `metric`, whose goal is
/// `(done)`, or the error.
fn best_cost(actions: &str, init: &str, metric: &str) -> Result<f64, String> {
    let goal = format!("(done)) (:metric {metric}");
    let source = small(actions, init, &goal);
    let (domain, problem) = load_combined_str(&source).expect("parses");
    ground(&domain, &problem).map_err(|error| error.to_string())?;

    let plan = solve(&source, &mut Astar::new(Box::new(HMax))).expect("solvable");
    Ok(plan.cost)
}

/// A metric is a weighted sum of fluents and steps, starts at its initial value and may have
/// fractions.
#[test]
fn metrics_weigh_fluents_and_steps() {
    let routes = "(:action long1 :parameters () :effect (p))
                  (:action long2 :parameters () :precondition (p) :effect (done))
                  (:action short :parameters () :effect (and (done) (increase (f) (h a))))";
    let init = "(= (f) 2) (= (h a) 1.75)";
    let cost = |metric| best_cost(routes, init, metric);

    assert_eq!(cost("minimize (f)"), Ok(2.0));
    assert_eq!(cost("minimize (total-time)"), Ok(1.0));
    assert_eq!(cost("minimize (+ (f) (* 2 (total-time)))"), Ok(5.75));
    assert_eq!(cost("minimize (+ (f) (* 0.5 (total-time)))"), Ok(3.0));
}

/// The cost of `(go)` for a metric that sums `(f)` and `total-cost`, which `(go)` raises by
/// `by`. Another action changes `(g)`.
fn summed_cost(by: &str) -> Result<f64, String> {
    let actions = format!(
        "(:action go :parameters () :effect (and (done) (increase (f) 1) (increase (total-cost) {by})))
         (:action other :parameters () :effect (increase (g) 1))"
    );
    let source = small(
        &actions,
        "(= (f) 0) (= (g) 1) (= (h a) 4) (= (total-cost) 0)",
        "(done)) (:metric minimize (+ (f) (total-cost))",
    );
    let source = source.replace("(:functions", "(:functions (total-cost)");
    let (domain, problem) = load_combined_str(&source).expect("parses");
    ground(&domain, &problem).map_err(|error| error.to_string())?;

    Ok(solve(&source, &mut Astar::new(Box::new(HMax)))
        .expect("solvable")
        .cost)
}

/// Every function of a metric counts, and an effect on one may not read a fluent that only
/// another action changes.
#[test]
fn metrics_follow_every_function_they_read() {
    assert_eq!(summed_cost("2"), Ok(3.0));
    assert_eq!(summed_cost("(h a)"), Ok(5.0));
    let error = summed_cost("(g)").expect_err("is rejected");
    assert!(error.contains("depends on the state"), "{error}");
}

/// `total-cost` may change in any way if the metric does not read it.
#[test]
fn an_unread_total_cost_is_free_to_change() {
    for effect in [
        "(assign (total-cost) 3)",
        "(decrease (total-cost) 3)",
        "(increase (total-cost) (g))",
        "(when (p) (increase (total-cost) 1))",
    ] {
        let actions = format!(
            "(:action go :parameters () :effect (and (done) (increase (f) 1) {effect}))
             (:action other :parameters () :effect (and (p) (increase (g) 1)))"
        );
        let init = "(= (f) 0) (= (g) 0) (= (total-cost) 0)";
        let source = small(&actions, init, "(done)) (:metric minimize (f)");
        let source = source.replace("(:functions", "(:functions (total-cost)");
        let plan = solve(&source, &mut Astar::new(Box::new(HMax))).expect("solvable");
        assert_eq!(plan.cost, 1.0, "{effect}");
    }
}

/// A domain that declares `total-time` means its own function, not the number of steps.
#[test]
fn a_declared_total_time_is_an_ordinary_function() {
    let source = small(
        "(:action go :parameters () :effect (and (done) (increase (total-time) 5)))",
        "(= (total-time) 2)",
        "(done)) (:metric minimize (total-time)",
    );
    let source = source.replace("(:functions", "(:functions (total-time)");
    let plan = solve(&source, &mut Astar::new(Box::new(HMax))).expect("solvable");
    assert_eq!(plan.cost, 7.0);
}

/// The bound of a proof counts units of operator cost, without the initial metric.
#[test]
fn proofs_bound_fractional_costs() {
    let source = small(
        "(:action go :parameters () :effect (and (done) (increase (f) 0.5)))",
        "(= (f) 2)",
        "(done)) (:metric minimize (f)",
    );
    let (domain, problem) = load_combined_str(&source).expect("parses");
    let task = ground(&domain, &problem).expect("grounds");
    let proof = |bound| prove_lower_bound(&task, bound, &SearchLimits::default());

    assert_eq!(task.metric.plan_cost(5), 2.5);
    assert!(proof(5).expect("supported").is_some());
    assert!(proof(6).expect("supported").is_none());
}

/// A metric whose change per action is not fixed, or that an action lowers, is rejected.
#[test]
fn metrics_without_fixed_costs_are_rejected() {
    let go = |effect| format!("(:action go :parameters () :effect (and (done) {effect}))");
    let error =
        |effect, init, metric| best_cost(&go(effect), init, metric).expect_err("is rejected");
    let init = "(= (f) 2) (= (g) 1)";

    let by_state = "(increase (f) (g)) (increase (g) 1)";
    assert!(error(by_state, init, "minimize (f)").contains("depends on the state"));
    assert!(error("(assign (f) 0)", init, "minimize (f)").contains("depends on the state"));
    assert!(error("(decrease (f) 1)", init, "minimize (f)").contains("lowers the plan cost"));
    let product = "minimize (* (f) (g))";
    assert!(error(by_state, init, product).contains("depends on the state"));
    assert!(error("(when (p) (increase (f) 1))", init, "minimize (f)").contains("`when`"));
    assert!(error("(increase (f) (/ 1 3))", init, "minimize (f)").contains("decimal places"));
    assert!(error("(increase (f) 1)", init, "maximize (f)").contains("`maximize`"));
    assert!(error("(increase (f) 1)", "", "minimize (f)").contains("no value in `:init`"));
    assert!(error("(increase (f) 1)", init, "minimize (nope)").contains("undeclared"));
}

/// Planners that cannot read comparisons, and proofs, reject the task instead of ignoring
/// them.
#[test]
fn other_planners_and_proofs_reject_comparisons() {
    let count = "(:action go :parameters () :effect (increase (f) 1))";
    let (domain, problem) =
        load_combined_str(&small(count, "(= (f) 0)", "(> (f) 1)")).expect("parses");
    let task = ground(&domain, &problem).expect("grounds");
    let limits = SearchLimits::default();

    let planners: [Box<dyn Planner>; 7] = [
        Box::new(Symbolic),
        Box::new(Decoupled),
        Box::new(BiDij::new()),
        Box::new(BibfsUc::new()),
        Box::new(Nbs::new(Box::new(HMax))),
        Box::new(Bae::new(Box::new(HMax))),
        Box::new(Pop::new(PopRanking::HAdd)),
    ];
    for mut planner in planners {
        let result = planner.solve(&task, &limits);
        let rejected = matches!(result, Err(MiniplanError::Unsupported(_)));
        assert!(rejected, "{}", planner.name());
    }

    for proof in [
        prove_lower_bound(&task, 1, &limits),
        prove_unsolvable(&task, &limits),
    ] {
        assert!(matches!(proof, Err(MiniplanError::Unsupported(_))));
    }
}

/// A goal that only becomes defined, although the assigned fluent cancels out, is no dead
/// end for the heuristics.
#[test]
fn assigning_a_fluent_that_cancels_out_defines_a_comparison() {
    let set = "(:action set :parameters () :effect (assign (f) 1))";
    for goal in [
        "(>= (- (f) (f)) 0)",
        "(>= (* (- (f) (f)) (g)) 0)",
        "(>= (* 0 (f)) 0)",
    ] {
        let source = small(set, "(= (g) 1)", goal);
        let heuristics: [Box<dyn Heuristic>; 4] = [
            Box::new(HZero),
            Box::new(HMax),
            Box::new(HLmCut),
            Box::new(HScp),
        ];
        for heuristic in heuristics {
            let name = heuristic.name().to_owned();
            let plan = solve(&source, &mut Astar::new(heuristic));
            assert_eq!(plan.map(|plan| plan.steps.len()), Some(1), "{name}: {goal}");
        }
    }
}

/// An operator that moves a comparison the wrong way does not reach it: nothing raises `(f)`
/// again once `finish` needs it to be low.
#[test]
fn wrong_way_changes_do_not_reach_a_comparison() {
    let actions = "(:action wait :parameters () :precondition (and (>= (f) 1) (not (done)))
                     :effect (decrease (f) 1))
                   (:action finish :parameters () :precondition (<= (f) 2) :effect (done))";
    let source = small(actions, "(= (f) 5)", "(and (done) (> (f) 2))");
    assert!(solve(&source, &mut Astar::new(Box::new(HZero))).is_none());
    assert!(solve(&source, &mut Astar::new(Box::new(HMax))).is_none());
}

/// If values grow without bound, blind search stops at its limit, while h^max sees that the
/// goal is out of reach.
#[test]
fn unbounded_values_end_at_the_limit() {
    let count = "(:action go :parameters () :effect (increase (f) 1))";
    let (domain, problem) =
        load_combined_str(&small(count, "(= (f) 0)", "(< (f) 0)")).expect("parses");
    let task = ground(&domain, &problem).expect("grounds");
    let limits = SearchLimits {
        node_budget: Some(100),
        ..SearchLimits::default()
    };

    let blind = Astar::new(Box::new(HZero)).solve(&task, &limits);
    assert!(
        matches!(blind, Ok(SearchOutcome::LimitReached(_))),
        "{blind:?}"
    );
    let informed = Astar::new(Box::new(HMax)).solve(&task, &limits);
    assert!(
        matches!(informed, Ok(SearchOutcome::Unsolvable(_))),
        "{informed:?}"
    );
}

/// An equality of functions that are not numeric is rejected, not read as a comparison.
#[test]
fn equality_of_object_functions_is_rejected() {
    let source = "(define (domain d) (:requirements :adl :object-fluents) (:types spot)
           (:predicates (done)) (:functions (at ?x - object) - spot)
           (:action go :parameters (?x ?y) :precondition (= (at ?x) (at ?y)) :effect (done)))
         (define (problem q) (:domain d) (:objects a b) (:init) (:goal (done)))";
    let (domain, problem) = load_combined_str(source).expect("parses");
    let error = ground(&domain, &problem)
        .expect_err("is rejected")
        .to_string();
    assert!(
        error.contains("undeclared numeric function `at`"),
        "{error}"
    );
}
