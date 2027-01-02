//! Property tests: plans are executable, and optimal planners find cheapest plans.
//!
//! Two generators feed the planners:
//!
//! - A random directed graph rendered as a PDDL "move a token" problem. A plain breadth-first
//!   search over the graph itself is the oracle for solvability and plan length.
//! - A random propositional task with multi-precondition operators, negative preconditions
//!   (also on initially-true facts) and non-unit costs. A uniform-cost search over the
//!   grounded states is the oracle for solvability and plan cost.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::fmt::Write as _;

use miniplan::ground::ground;
use miniplan::heuristic::{HFF, HLmCut, HMax, HScp, HZero};
use miniplan::pddl_io::load_combined_str;
use miniplan::plan::Plan;
use miniplan::search::{
    Astar, Bae, Bfs, BiDij, BibfsUc, Decoupled, Gbfs, HValue, Heuristic, Nbs, Planner, Portfolio,
    SearchLimits, SearchOutcome, Symbolic,
};
use miniplan::task::{State, Task};
use proptest::prelude::*;

use crate::validation::validate;

/// Largest number of graph nodes a generated case uses.
const MAX_NODES: usize = 7;

/// Domain shared by every case: one token moves along directed edges.
const DOMAIN: &str = "
(define (domain graph-walk)
    (:requirements :strips :typing)
    (:types node)
    (:predicates (at ?n - node) (edge ?from ?to - node))
    (:action move
        :parameters (?from ?to - node)
        :precondition (and (at ?from) (edge ?from ?to))
        :effect (and (at ?to) (not (at ?from)))))
";

/// A generated graph-walk problem: the token starts at node 0 and must reach `goal`.
#[derive(Debug, Clone)]
pub(crate) struct GraphCase {
    /// Number of nodes, named `n0` to `n{nodes - 1}`. At least 2.
    nodes: usize,
    /// Directed edges as `(from, to)` node indices, without self-loops.
    edges: Vec<(usize, usize)>,
    /// Index of the goal node. Never 0, so every plan has at least one step.
    goal: usize,
}

impl GraphCase {
    /// Renders the domain and problem as one PDDL source string.
    pub(crate) fn to_pddl(&self) -> String {
        let objects: Vec<String> = (0..self.nodes).map(|n| format!("n{n}")).collect();
        let edges = self
            .edges
            .iter()
            .fold(String::new(), |mut edges, (from, to)| {
                write!(edges, " (edge n{from} n{to})").expect("writing to a String cannot fail");
                edges
            });

        format!(
            "{DOMAIN}\n(define (problem walk) (:domain graph-walk)\n  (:objects {} - node)\n  (:init (at n0){edges})\n  (:goal (at n{})))",
            objects.join(" "),
            self.goal
        )
    }

    /// Length of the shortest path from node 0 to the goal, or `None` if unreachable.
    pub(crate) fn shortest_path_len(&self) -> Option<usize> {
        let mut distance = vec![None; self.nodes];
        distance[0] = Some(0);
        let mut queue = VecDeque::from([0]);

        while let Some(node) = queue.pop_front() {
            let next_distance = distance[node].map(|d: usize| d + 1);
            for &(_, to) in self.edges.iter().filter(|(from, _)| *from == node) {
                if distance[to].is_none() {
                    distance[to] = next_distance;
                    queue.push_back(to);
                }
            }
        }

        distance[self.goal]
    }
}

/// Strategy for [`GraphCase`]s with 2 to [`MAX_NODES`] nodes and random edges.
pub(crate) fn graph_case() -> impl Strategy<Value = GraphCase> {
    (2..=MAX_NODES).prop_flat_map(|nodes| {
        let edge = (0..nodes, 0..nodes).prop_filter("no self-loops", |(a, b)| a != b);
        let edges = proptest::collection::vec(edge, 0..nodes * 2);

        (edges, 1..nodes).prop_map(move |(edges, goal)| GraphCase { nodes, edges, goal })
    })
}

/// Grounds a generated case. Generated PDDL is always well-formed, so failures are bugs.
pub(crate) fn ground_case(case: &GraphCase) -> Task {
    let (domain, problem) = load_combined_str(&case.to_pddl()).expect("generated PDDL parses");

    ground(&domain, &problem).expect("generated problem grounds")
}

/// Returns `true` when `plan` is applicable step by step from the initial state and ends in
/// a goal state.
pub(crate) fn plan_reaches_goal(task: &Task, plan: &Plan) -> bool {
    let mut state = task.init.clone();
    for step in &plan.steps {
        let op = &task.operators[step.op_id.expect("grounded plans carry operator ids").0];
        if !state.applicable(op) {
            return false;
        }

        state = state.apply(op);
    }

    state.satisfies(&task.goal_pos, &task.goal_neg)
}

/// Runs `planner` with the default limits and returns its plan, or `None` if it proves
/// unsolvability.
///
/// # Panics
///
/// Panics when the planner errors or reports a limit. The tasks are tiny, so neither the
/// default node budget nor the default time budget is ever reached. Also panics when a
/// plan's statistics count fewer generated nodes than plan steps, since every step
/// generates at least one node. [`Symbolic`], [`Decoupled`] and [`Portfolio`] are exempt: their
/// nodes stand for many states.
fn solve(planner: &mut dyn Planner, task: &Task) -> Option<Plan> {
    match planner.solve(task, &SearchLimits::default()) {
        Ok(SearchOutcome::Plan(plan, stats)) => {
            assert!(
                stats.nodes_generated >= stats.plan_length as u64
                    || ["symbolic", "decoupled", "portfolio"].contains(&planner.name()),
                "{} generated {} nodes for a {}-step plan",
                planner.name(),
                stats.nodes_generated,
                stats.plan_length
            );
            Some(plan)
        }
        Ok(SearchOutcome::Unsolvable(_)) => None,
        other => panic!("{} returned {other:?}", planner.name()),
    }
}

/// The planners under test, paired with whether they guarantee shortest plans.
///
/// The heuristic planners get admissible heuristics, since they only promise optimal plans
/// with one. `BibfsUc` is optimal by step count, which matches cost here because every
/// generated action costs 1.
fn planners() -> Vec<(Box<dyn Planner>, bool)> {
    vec![
        (Box::new(Bfs::new()), true),
        (Box::new(Astar::new(Box::new(HMax))), true),
        (Box::new(BiDij::new()), true),
        (Box::new(Symbolic), true),
        (Box::new(Decoupled), true),
        (Box::new(Portfolio), true),
        (Box::new(Nbs::new(Box::new(HMax))), true),
        (Box::new(Bae::new(Box::new(HZero))), true),
        (Box::new(BibfsUc::new()), true),
        (Box::new(Gbfs::new(Box::new(HFF))), false),
    ]
}

proptest! {
    /// Every planner agrees with the oracle on solvability, returns executable plans, and the
    /// optimal planners return plans of the oracle's length.
    #[test]
    fn plans_are_valid_and_optimal_where_promised(case in graph_case()) {
        let task = ground_case(&case);
        let oracle = case.shortest_path_len();

        for (mut planner, optimal) in planners() {
            let plan = solve(planner.as_mut(), &task);
            prop_assert_eq!(plan.is_some(), oracle.is_some(), "{} solvability", planner.name());

            if let (Some(plan), Some(shortest)) = (plan, oracle) {
                prop_assert!(plan_reaches_goal(&task, &plan), "{} plan invalid", planner.name());
                if optimal {
                    prop_assert_eq!(plan.len(), shortest, "{} not optimal", planner.name());
                }
            }
        }
    }
}

/// Largest number of facts a generated propositional case uses.
const MAX_FACTS: usize = 5;

/// Largest number of operators a generated propositional case uses.
const MAX_OPS: usize = 6;

/// One operator of a [`PropCase`], over fact indices.
#[derive(Debug, Clone)]
struct PropOp {
    /// Facts that must hold.
    pre_pos: Vec<usize>,
    /// Facts that must not hold.
    pre_neg: Vec<usize>,
    /// Facts the operator adds.
    add: Vec<usize>,
    /// Facts the operator deletes (never also added).
    del: Vec<usize>,
    /// Action cost, at least 1.
    cost: u32,
}

/// A generated propositional task over nullary facts `f0` to `f{facts - 1}`.
#[derive(Debug, Clone)]
pub(crate) struct PropCase {
    /// Number of facts.
    facts: usize,
    /// Facts true in the initial state.
    init: Vec<usize>,
    /// Facts the goal requires.
    goal: Vec<usize>,
    /// The operators, named `a0`, `a1`, ...
    ops: Vec<PropOp>,
}

impl PropCase {
    /// Renders the domain and problem, without a metric, as one PDDL source string.
    pub(crate) fn to_pddl(&self) -> String {
        self.to_pddl_with("")
    }

    /// Renders the domain and problem as one PDDL source string, with `metric` after the goal.
    fn to_pddl_with(&self, metric: &str) -> String {
        let atoms = |facts: &[usize]| {
            facts.iter().fold(String::new(), |mut out, f| {
                write!(out, " (f{f})").expect("writing to a String cannot fail");
                out
            })
        };
        let negated = |facts: &[usize]| {
            facts.iter().fold(String::new(), |mut out, f| {
                write!(out, " (not (f{f}))").expect("writing to a String cannot fail");
                out
            })
        };

        let predicates = atoms(&(0..self.facts).collect::<Vec<_>>());
        let mut pddl = format!(
            "(define (domain prop)\n  (:requirements :strips :negative-preconditions :action-costs)\n  (:predicates{predicates})\n  (:functions (total-cost))"
        );
        for (i, op) in self.ops.iter().enumerate() {
            write!(
                pddl,
                "\n  (:action a{i} :parameters ()\n    :precondition (and{}{})\n    :effect (and{}{} (increase (total-cost) {})))",
                atoms(&op.pre_pos),
                negated(&op.pre_neg),
                atoms(&op.add),
                negated(&op.del),
                op.cost
            )
            .expect("writing to a String cannot fail");
        }
        write!(
            pddl,
            ")\n(define (problem prop-1) (:domain prop)\n  (:init{})\n  (:goal (and{})) {metric})",
            atoms(&self.init),
            atoms(&self.goal)
        )
        .expect("writing to a String cannot fail");

        pddl
    }
}

/// Strategy for a subset of `0..facts` with at most `max` elements.
fn fact_subset(facts: usize, max: usize) -> impl Strategy<Value = Vec<usize>> {
    proptest::collection::btree_set(0..facts, 0..=max.min(facts))
        .prop_map(|set| set.into_iter().collect())
}

/// Strategy for one [`PropOp`] over `facts` facts.
fn prop_op(facts: usize) -> impl Strategy<Value = PropOp> {
    (
        fact_subset(facts, 2),
        fact_subset(facts, 1),
        fact_subset(facts, 2),
        fact_subset(facts, 2),
        1..=5u32,
    )
        .prop_filter_map(
            "needs an add effect",
            |(pre_pos, pre_neg, add, del, cost)| {
                let pre_neg: Vec<usize> = pre_neg
                    .into_iter()
                    .filter(|f| !pre_pos.contains(f))
                    .collect();
                let del: Vec<usize> = del.into_iter().filter(|f| !add.contains(f)).collect();
                (!add.is_empty()).then_some(PropOp {
                    pre_pos,
                    pre_neg,
                    add,
                    del,
                    cost,
                })
            },
        )
}

/// Strategy for [`PropCase`]s with 2 to [`MAX_FACTS`] facts and 1 to [`MAX_OPS`] operators.
pub(crate) fn prop_case() -> impl Strategy<Value = PropCase> {
    (2..=MAX_FACTS).prop_flat_map(|facts| {
        (
            fact_subset(facts, facts),
            fact_subset(facts, 3).prop_filter("goal is not empty", |goal| !goal.is_empty()),
            proptest::collection::vec(prop_op(facts), 1..=MAX_OPS),
        )
            .prop_map(move |(init, goal, ops)| PropCase {
                facts,
                init,
                goal,
                ops,
            })
    })
}

/// Cheapest plan cost of `task` by uniform-cost search over grounded states, or `None` if the
/// goal is unreachable.
pub(crate) fn cheapest_cost(task: &Task) -> Option<u64> {
    let mut best: HashMap<State, u64> = HashMap::from([(task.init.clone(), 0)]);
    let mut open = BinaryHeap::from([(Reverse(0u64), 0usize)]);
    let mut states = vec![task.init.clone()];

    while let Some((Reverse(g), idx)) = open.pop() {
        let state = states[idx].clone();
        if best[&state] < g {
            continue;
        }
        if state.satisfies(&task.goal_pos, &task.goal_neg) {
            return Some(g);
        }

        for op in task.operators.iter().filter(|op| state.applicable(op)) {
            let next = state.apply(op);
            let next_g = g + u64::from(op.cost);
            if best.get(&next).is_none_or(|&old| next_g < old) {
                best.insert(next.clone(), next_g);
                states.push(next);
                open.push((Reverse(next_g), states.len() - 1));
            }
        }
    }

    None
}

/// The planners under test on [`PropCase`]s, paired with whether they guarantee cheapest
/// plans. BFS and `BibfsUc` minimise steps, not cost, so they only need valid plans here.
fn cost_planners() -> Vec<(Box<dyn Planner>, bool)> {
    vec![
        (Box::new(Bfs::new()), false),
        (Box::new(BibfsUc::new()), false),
        (Box::new(Gbfs::new(Box::new(HFF))), false),
        (Box::new(Astar::new(Box::new(HMax))), true),
        (Box::new(BiDij::new()), true),
        (Box::new(Symbolic), true),
        (Box::new(Decoupled), true),
        (Box::new(Portfolio), true),
        (Box::new(Nbs::new(Box::new(HMax))), true),
        (Box::new(Nbs::new(Box::new(HZero))), true),
        (Box::new(Bae::new(Box::new(HMax))), true),
        (Box::new(Bae::new(Box::new(HZero))), true),
        (Box::new(Astar::new(Box::new(HLmCut))), true),
        (Box::new(Nbs::new(Box::new(HLmCut))), true),
        (Box::new(Bae::new(Box::new(HLmCut))), true),
        (Box::new(Astar::new(Box::new(HScp))), true),
        (Box::new(Nbs::new(Box::new(HScp))), true),
        (Box::new(Bae::new(Box::new(HScp))), true),
    ]
}

proptest! {
    /// On propositional tasks with negative preconditions and weighted action costs, every planner
    /// agrees with the oracle on solvability and returns executable plans, and the optimal
    /// planners return plans of the oracle's cost.
    #[test]
    fn cost_plans_are_valid_and_optimal_where_promised(
        case in prop_case(),
        weight in prop::sample::select(vec!["1", "0.5", "0.25"]),
    ) {
        let metric = format!("(:metric minimize (+ 3 (* {weight} (total-cost))))");
        let pddl = case.to_pddl_with(&metric);
        let (domain, problem) = load_combined_str(&pddl).expect("generated PDDL parses");
        let task = ground(&domain, &problem).expect("generated problem grounds");
        let oracle = cheapest_cost(&task);

        for (mut planner, optimal) in cost_planners() {
            let plan = solve(planner.as_mut(), &task);
            prop_assert_eq!(plan.is_some(), oracle.is_some(), "{} solvability", planner.name());

            if let (Some(plan), Some(cheapest)) = (plan, oracle) {
                let verdict = validate(&domain, &problem, &plan);
                prop_assert_eq!(verdict, Ok(()), "{} plan invalid", planner.name());
                let cheapest = task.metric.plan_cost(cheapest);
                if optimal {
                    prop_assert!(
                        (plan.cost - cheapest).abs() < 1e-9,
                        "{} not optimal: {} > {cheapest}",
                        planner.name(),
                        plan.cost
                    );
                }
            }
        }
    }
}

/// Regression: a negative precondition on an initially-true fact made the relaxed planning
/// graph rate the goal unreachable, so NBS and BAE* reported the solvable grid as unsolvable.
#[test]
fn negative_precondition_on_initial_fact_is_relaxed_reachable() {
    let src = include_str!("../../../../examples/pddl/grid.pddl");
    let (domain, problem) = load_combined_str(src).expect("grid parses");
    let task = ground(&domain, &problem).expect("grid grounds");

    for mut planner in [
        Box::new(Nbs::new(Box::new(HMax))) as Box<dyn Planner>,
        Box::new(Bae::new(Box::new(HMax))),
    ] {
        let plan = solve(planner.as_mut(), &task);
        assert_eq!(plan.map(|p| p.len()), Some(5), "{}", planner.name());
    }
}

/// Regression: expanding a node in NBS and BAE* dropped another open node's entries from
/// their `g` heaps, so the stopping bound fired early and NBS returned the cost-6 plan
/// `a0, a1` instead of the cost-5 plan `a0, a2`.
#[test]
fn nbs_and_bae_keep_open_nodes_in_their_bounds() {
    let op = |pre_pos: &[usize], pre_neg: &[usize], add: &[usize], del: &[usize], cost| PropOp {
        pre_pos: pre_pos.to_vec(),
        pre_neg: pre_neg.to_vec(),
        add: add.to_vec(),
        del: del.to_vec(),
        cost,
    };
    let case = PropCase {
        facts: 2,
        init: vec![0],
        goal: vec![0, 1],
        ops: vec![
            op(&[], &[], &[1], &[0], 4),
            op(&[], &[0], &[0, 1], &[], 2),
            op(&[1], &[], &[0], &[], 1),
        ],
    };
    let (domain, problem) = load_combined_str(&case.to_pddl()).expect("case parses");
    let task = ground(&domain, &problem).expect("case grounds");

    for mut planner in [
        Box::new(Nbs::new(Box::new(HMax))) as Box<dyn Planner>,
        Box::new(Nbs::new(Box::new(HZero))),
        Box::new(Bae::new(Box::new(HMax))),
        Box::new(Bae::new(Box::new(HZero))),
    ] {
        let plan = solve(planner.as_mut(), &task).expect("case is solvable");
        assert!(
            (plan.cost - 5.0).abs() < 1e-9,
            "{}: cost {}",
            planner.name(),
            plan.cost
        );
    }
}

/// Regression: `BiDij` looped forever when the goal was unreachable but backward regression
/// kept producing new subgoals (here through the `n3 <-> n5` cycle).
#[test]
fn bidij_reports_unreachable_goal_as_unsolvable() {
    let case = GraphCase {
        nodes: 6,
        edges: vec![(0, 2), (3, 5), (5, 3)],
        goal: 5,
    };

    assert!(solve(&mut BiDij::new(), &ground_case(&case)).is_none());
}

/// Regression: `BibfsUc` looped forever on the same kind of unreachable goal, because it
/// only stopped once both frontiers were empty and backward regression never runs dry.
#[test]
fn bibfs_uc_reports_unreachable_goal_as_unsolvable() {
    let case = GraphCase {
        nodes: 6,
        edges: vec![(0, 2), (3, 5), (5, 3)],
        goal: 5,
    };

    assert!(solve(&mut BibfsUc::new(), &ground_case(&case)).is_none());
}

/// Regression: the scrambled eight puzzle's initial state did not match the five moves its
/// comment lists, which made it unsolvable. It is five moves from the goal again.
#[test]
fn scrambled_eight_puzzle_is_five_moves_from_the_goal() {
    let src = include_str!("../../../../examples/pddl/eight-puzzle.pddl");
    let (domain, problem) =
        miniplan::pddl_io::load_combined_str_named(src, None, Some("eight-puzzle-scrambled"))
            .expect("example parses");
    let task = ground(&domain, &problem).expect("example grounds");

    let plan = solve(&mut Bfs::new(), &task).expect("the puzzle is solvable");
    assert_eq!(plan.len(), 5);
}

/// Regression: GBFS with h^FF stalled on logistics with a few cities. A truck "driving" to
/// its own location adds and deletes its position; while deletes won that stranded the
/// truck, and h^FF rated those dead ends 0 instead of infinite. It used to hit 20 000
/// expansions without a plan. Now h^FF rates dead ends as infinite and such a drive is a
/// no-op (adds win), and GBFS follows the h^FF descent directly.
#[test]
fn gbfs_hff_avoids_dead_ends_on_logistics() {
    let task = ground_scaled_logistics(3, 4, 6);
    let limits = SearchLimits {
        node_budget: Some(200),
        ..SearchLimits::default()
    };

    let outcome = Gbfs::new(Box::new(HFF))
        .solve(&task, &limits)
        .expect("gbfs accepts the task");

    let SearchOutcome::Plan(plan, _) = outcome else {
        panic!("gbfs with h^FF found no plan: {outcome:?}");
    };
    assert!(plan_reaches_goal(&task, &plan));
}

/// The bundled logistics domain with `cities` cities of `locations` locations each, one
/// truck per city at its first location, and `packages` packages, each moved within its
/// city.
fn ground_scaled_logistics(cities: usize, locations: usize, packages: usize) -> Task {
    let source = include_str!("../../../../examples/pddl/logistics.pddl");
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

    let src = format!(
        "{domain}(define (problem scaled) (:domain logistics) (:objects{objects}) \
         (:init{init}) (:goal (and{goal})))"
    );
    let (domain, problem) = load_combined_str(&src).expect("generated task parses");

    ground(&domain, &problem).expect("generated task grounds")
}

/// An admissible but inconsistent heuristic: 5 in the state that holds only `f1`, else 0.
struct Inconsistent;

impl Heuristic for Inconsistent {
    fn name(&self) -> &'static str {
        "inconsistent"
    }

    fn estimate(&self, task: &Task, state: &State) -> HValue {
        let holds = |name: &str| {
            let fact = task.facts.iter().position(|fact| fact.predicate == name);
            fact.is_some_and(|fact| state.0.contains(fact))
        };

        HValue(if holds("f1") { 5.0 } else { 0.0 })
    }
}

/// A* expands a state again when it finds a cheaper path to it after its first expansion.
/// The cheap path to `f2` leads through `f1`, which the heuristic holds back.
#[test]
fn astar_reopens_states_under_an_inconsistent_heuristic() {
    let (domain, problem) = load_combined_str(
        "(define (domain d) (:requirements :strips :action-costs)
           (:predicates (f0) (f1) (f2) (f3)) (:functions (total-cost))
           (:action detour :parameters () :precondition (f0)
             :effect (and (not (f0)) (f1) (increase (total-cost) 1)))
           (:action back :parameters () :precondition (f1)
             :effect (and (not (f1)) (f2) (increase (total-cost) 1)))
           (:action direct :parameters () :precondition (f0)
             :effect (and (not (f0)) (f2) (increase (total-cost) 4)))
           (:action finish :parameters () :precondition (f2)
             :effect (and (not (f2)) (f3) (increase (total-cost) 5))))
         (define (problem p) (:domain d) (:init (f0) (= (total-cost) 0)) (:goal (f3))
           (:metric minimize (total-cost)))",
    )
    .expect("source parses");
    let task = ground(&domain, &problem).expect("source grounds");

    let plan = solve(&mut Astar::new(Box::new(Inconsistent)), &task).expect("solvable");
    assert!((plan.cost - 7.0).abs() < 1e-9, "cost {}", plan.cost);
}
