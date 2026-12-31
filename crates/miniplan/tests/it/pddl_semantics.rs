//! Small PDDL tasks whose correct outcome is known by hand, one per feature the grounder
//! must read exactly: quantifiers, conditional and quantified effects, disjunctive goals,
//! undeclared predicates, case-insensitive names and action costs from numeric fluents.
//!
//! The plan-validity tests replay plans on the grounded task itself, so they cannot see a
//! grounding mistake. These cases compare against the expected plans instead.

use miniplan::error::MiniplanError;
use miniplan::pddl_io::load_combined_str;
use miniplan::search::{PlannerChoice, PlannerKind, SearchLimits, SearchOutcome, Solver};

/// What solving a case must give.
#[derive(Debug)]
enum Expected {
    /// A plan with exactly these steps.
    Plan(&'static [&'static str]),
    /// A proof that no plan exists.
    Unsolvable,
    /// An error whose message contains this text.
    Error(&'static str),
}

/// One task with its expected outcome for the grounded A* (h^max) and for lifted BFS.
struct Case {
    /// Short name for failure messages.
    name: &'static str,
    /// Domain and problem in one source.
    pddl: &'static str,
    /// Expected outcome of the grounded planner.
    grounded: Expected,
    /// Expected outcome of the lifted planner.
    lifted: Expected,
}

/// The cases, each a former bug of the grounder or the lifted translator.
const CASES: &[Case] = &[
    Case {
        name: "unmet forall precondition",
        pddl: "(define (domain d) (:requirements :strips :universal-preconditions)
                 (:predicates (ok ?x) (done))
                 (:action fin :parameters () :precondition (forall (?x) (ok ?x)) :effect (done)))
               (define (problem p) (:domain d) (:objects a b) (:init (ok a)) (:goal (done)))",
        grounded: Expected::Unsolvable,
        lifted: Expected::Error("quantified precondition"),
    },
    Case {
        name: "met forall precondition",
        pddl: "(define (domain d) (:requirements :strips :universal-preconditions)
                 (:predicates (ok ?x) (done))
                 (:action fin :parameters () :precondition (and (forall (?x) (ok ?x))) :effect (done)))
               (define (problem p) (:domain d) (:objects a b) (:init (ok a) (ok b)) (:goal (done)))",
        grounded: Expected::Plan(&["fin"]),
        lifted: Expected::Error("quantified precondition"),
    },
    Case {
        name: "unmet exists precondition",
        pddl: "(define (domain d) (:requirements :strips :existential-preconditions)
                 (:predicates (ok ?x) (done))
                 (:action fin :parameters () :precondition (exists (?x) (ok ?x)) :effect (done)))
               (define (problem p) (:domain d) (:objects a b) (:init) (:goal (done)))",
        grounded: Expected::Unsolvable,
        lifted: Expected::Error("quantified precondition"),
    },
    Case {
        name: "unreachable quantified goal",
        pddl: "(define (domain d) (:requirements :strips :universal-preconditions)
                 (:predicates (ok ?x))
                 (:action noop :parameters () :precondition () :effect ()))
               (define (problem p) (:domain d) (:objects a b) (:init (ok a))
                 (:goal (forall (?x) (ok ?x))))",
        grounded: Expected::Unsolvable,
        lifted: Expected::Unsolvable,
    },
    Case {
        name: "disjunctive goal",
        pddl: "(define (domain d) (:requirements :strips :disjunctive-preconditions)
                 (:predicates (p) (q))
                 (:action mq :parameters () :precondition () :effect (q))
                 (:action mp :parameters () :precondition (q) :effect (p)))
               (define (problem p) (:domain d) (:init) (:goal (or (p) (q))))",
        grounded: Expected::Error("disjunctive goal"),
        lifted: Expected::Error("disjunctive goal"),
    },
    Case {
        name: "when with a disjunctive condition",
        pddl: "(define (domain d) (:requirements :adl)
                 (:predicates (p) (q) (r) (g))
                 (:action a :parameters () :precondition () :effect (when (or (p) (q)) (not (r))))
                 (:action b :parameters () :precondition (r) :effect (g)))
               (define (problem p) (:domain d) (:init (p) (r)) (:goal (and (g) (not (r)))))",
        grounded: Expected::Plan(&["b", "a"]),
        lifted: Expected::Error("conditional or quantified effect"),
    },
    Case {
        name: "when with a negated equality",
        pddl: "(define (domain d) (:requirements :adl)
                 (:predicates (done) (at ?x) (road ?y) (p))
                 (:action a :parameters (?x ?y) :precondition (done)
                   :effect (and (at ?x) (when (and (not (= ?y ?x)) (road ?y)) (not (p))))))
               (define (problem p) (:domain d) (:objects a b) (:init (done) (p) (road b))
                 (:goal (and (at a) (not (p)))))",
        grounded: Expected::Plan(&["a(a,b)"]),
        lifted: Expected::Error("conditional or quantified effect"),
    },
    Case {
        name: "forall delete effect",
        pddl: "(define (domain d) (:requirements :adl)
                 (:predicates (on ?x) (g))
                 (:action clear :parameters () :precondition ()
                   :effect (and (g) (forall (?x) (not (on ?x))))))
               (define (problem p) (:domain d) (:objects a b) (:init (on a) (on b))
                 (:goal (and (g) (not (on b)))))",
        grounded: Expected::Plan(&["clear"]),
        lifted: Expected::Error("conditional or quantified effect"),
    },
    Case {
        name: "undeclared predicate",
        pddl: "(define (domain d) (:requirements :strips)
                 (:predicates (have ?x) (done))
                 (:action fin :parameters (?x) :precondition (missing ?x) :effect (done)))
               (define (problem p) (:domain d) (:objects a) (:init) (:goal (done)))",
        grounded: Expected::Error("undeclared predicate `missing`"),
        lifted: Expected::Error("undeclared predicate `missing`"),
    },
    Case {
        name: "unknown object in init",
        pddl: "(define (domain d) (:requirements :strips)
                 (:predicates (at ?x) (done))
                 (:action fin :parameters (?x) :precondition (at ?x) :effect (done)))
               (define (problem p) (:domain d) (:objects a) (:init (at b)) (:goal (done)))",
        grounded: Expected::Error("unknown object `b`"),
        lifted: Expected::Error("unknown object `b`"),
    },
    Case {
        name: "undeclared predicate in a derived body",
        pddl: "(define (domain d) (:requirements :strips :derived-predicates)
                 (:predicates (st ?x) (done))
                 (:derived (ok ?x) (not (missing ?x)))
                 (:action fin :parameters (?x) :precondition (ok ?x) :effect (done)))
               (define (problem p) (:domain d) (:objects a) (:init) (:goal (done)))",
        grounded: Expected::Error("undeclared predicate `missing`"),
        lifted: Expected::Error("derived predicate"),
    },
    Case {
        name: "recursive derived predicate that actions change",
        pddl: "(define (domain d) (:requirements :strips :derived-predicates)
                 (:predicates (source ?x) (line ?x ?y) (closed ?x ?y))
                 (:derived (fed ?x) (or (source ?x)
                   (exists (?y) (and (fed ?y) (line ?y ?x) (closed ?y ?x)))))
                 (:action close :parameters (?x ?y) :precondition (and (fed ?x) (line ?x ?y))
                   :effect (closed ?x ?y)))
               (define (problem p) (:domain d) (:objects a b c)
                 (:init (source a) (line a b) (line b c) (line c a)) (:goal (fed c)))",
        grounded: Expected::Plan(&["close(a,b)", "close(b,c)"]),
        lifted: Expected::Error("derived predicate"),
    },
    Case {
        name: "derived predicates lose their support",
        pddl: "(define (domain d) (:requirements :strips :derived-predicates)
                 (:predicates (source ?x) (line ?x ?y) (closed ?x ?y) (off))
                 (:derived (dark ?x) (not (fed ?x)))
                 (:derived (fed ?x) (or (source ?x)
                   (exists (?y) (and (fed ?y) (line ?y ?x) (closed ?y ?x)))))
                 (:action open :parameters (?x ?y) :precondition (fed ?y)
                   :effect (not (closed ?x ?y)))
                 (:action finish :parameters () :precondition (dark b) :effect (off)))
               (define (problem p) (:domain d) (:objects a b c)
                 (:init (source a) (line a b) (line b c) (line c b) (closed a b) (closed b c)
                   (closed c b))
                 (:goal (and (off) (dark c) (not (fed b)))))",
        grounded: Expected::Plan(&["open(a,b)", "finish"]),
        lifted: Expected::Error("derived predicate"),
    },
    Case {
        name: "derived predicate that depends on its own negation",
        pddl: "(define (domain d) (:requirements :strips :derived-predicates)
                 (:predicates (a))
                 (:derived (p) (or (a) (q)))
                 (:derived (q) (not (p)))
                 (:action go :parameters () :precondition (p) :effect (a)))
               (define (problem p) (:domain d) (:init) (:goal (a)))",
        grounded: Expected::Error("own negation"),
        lifted: Expected::Error("derived predicate"),
    },
    Case {
        name: "derived predicate in init",
        pddl: "(define (domain d) (:requirements :strips :derived-predicates)
                 (:predicates (a))
                 (:derived (p) (a))
                 (:action go :parameters () :precondition (p) :effect (a)))
               (define (problem p) (:domain d) (:init (p)) (:goal (a)))",
        grounded: Expected::Error("`:init` sets the derived predicate `p`"),
        lifted: Expected::Error("derived predicate"),
    },
    Case {
        name: "derived predicate in an effect",
        pddl: "(define (domain d) (:requirements :strips :derived-predicates)
                 (:predicates (a))
                 (:derived (p) (a))
                 (:action go :parameters () :precondition () :effect (p)))
               (define (problem p) (:domain d) (:init) (:goal (a)))",
        grounded: Expected::Error("appears in action effects"),
        lifted: Expected::Error("derived predicate"),
    },
    Case {
        name: "metric over another fluent",
        pddl: "(define (domain d) (:requirements :strips :numeric-fluents)
                 (:predicates (done)) (:functions (cost))
                 (:action fin :parameters () :precondition ()
                   :effect (and (done) (increase (cost) 5))))
               (define (problem p) (:domain d) (:init (= (cost) 0)) (:goal (done))
                 (:metric minimize (cost)))",
        grounded: Expected::Error("metric other than (minimize (total-cost))"),
        lifted: Expected::Error("metric other than (minimize (total-cost))"),
    },
    Case {
        name: "names in mixed case",
        pddl: "(define (domain d) (:requirements :strips)
                 (:predicates (done))
                 (:action Fin :parameters () :precondition () :effect (DONE)))
               (define (problem p) (:domain D) (:init) (:goal (done)))",
        grounded: Expected::Plan(&["fin"]),
        lifted: Expected::Plan(&["fin"]),
    },
    Case {
        name: "action costs from a numeric fluent",
        pddl: "(define (domain d) (:requirements :strips :action-costs)
                 (:predicates (at ?x) (road ?a ?b))
                 (:functions (dist ?a ?b) (total-cost))
                 (:action go :parameters (?a ?b) :precondition (and (at ?a) (road ?a ?b))
                   :effect (and (not (at ?a)) (at ?b) (increase (total-cost) (dist ?a ?b)))))
               (define (problem p) (:domain d) (:objects s m t)
                 (:init (at s) (road s t) (road s m) (road m t)
                   (= (dist s t) 10) (= (dist s m) 1) (= (dist m t) 1) (= (total-cost) 0))
                 (:goal (at t)) (:metric minimize (total-cost)))",
        grounded: Expected::Plan(&["go(s,m)", "go(m,t)"]),
        lifted: Expected::Error("numeric fluent"),
    },
    Case {
        name: "durative action",
        pddl: "(define (domain d) (:requirements :strips :durative-actions)
                 (:predicates (done))
                 (:durative-action go :parameters () :duration (= ?duration 5)
                   :condition () :effect (at end (done))))
               (define (problem p) (:domain d) (:init) (:goal (done)))",
        grounded: Expected::Error("durative action `go`"),
        lifted: Expected::Error("durative action `go`"),
    },
    Case {
        name: "problem constraints",
        pddl: "(define (domain d) (:requirements :strips :constraints)
                 (:predicates (done) (bad))
                 (:action unsafe :parameters () :precondition () :effect (and (bad) (done))))
               (define (problem p) (:domain d) (:init) (:goal (done))
                 (:constraints (always (not (bad)))))",
        grounded: Expected::Error("`:constraints`"),
        lifted: Expected::Error("`:constraints`"),
    },
    Case {
        name: "timed initial literal",
        pddl: "(define (domain d) (:requirements :strips :timed-initial-literals)
                 (:predicates (open) (done))
                 (:action go :parameters () :precondition (open) :effect (done)))
               (define (problem p) (:domain d) (:init (at 5 (open))) (:goal (done)))",
        grounded: Expected::Error("timed initial literal"),
        lifted: Expected::Error("timed initial literal"),
    },
    Case {
        name: "either type of a parameter",
        pddl: "(define (domain d) (:requirements :strips :typing) (:types a b)
                 (:predicates (done))
                 (:action go :parameters (?x - (either a b)) :precondition () :effect (done)))
               (define (problem p) (:domain d) (:objects o - b) (:init) (:goal (done)))",
        grounded: Expected::Error("type `(either a b)`"),
        lifted: Expected::Error("type `(either a b)`"),
    },
    Case {
        name: "action without a cost under a metric",
        pddl: "(define (domain d) (:requirements :strips :action-costs)
                 (:predicates (mid) (done)) (:functions (total-cost))
                 (:action free1 :parameters () :precondition () :effect (mid))
                 (:action free2 :parameters () :precondition (mid) :effect (done))
                 (:action paid :parameters () :precondition ()
                   :effect (and (done) (increase (total-cost) 1))))
               (define (problem p) (:domain d) (:init (= (total-cost) 0)) (:goal (done))
                 (:metric minimize (total-cost)))",
        grounded: Expected::Plan(&["free1", "free2"]),
        lifted: Expected::Plan(&["paid"]),
    },
    Case {
        name: "unknown object in an equality",
        pddl: "(define (domain d) (:requirements :strips :equality)
                 (:predicates (done))
                 (:action go :parameters (?x) :precondition (= ?x house) :effect (done)))
               (define (problem p) (:domain d) (:objects home) (:init) (:goal (done)))",
        grounded: Expected::Error("unknown object `house`"),
        lifted: Expected::Error("not an object"),
    },
    Case {
        name: "disjunctions that multiply out too far",
        pddl: "(define (domain d) (:requirements :adl)
                 (:predicates (p ?x) (q ?x) (done))
                 (:action go :parameters ()
                   :precondition (forall (?x) (or (p ?x) (q ?x))) :effect (done))
                 (:action set :parameters (?x) :precondition () :effect (and (p ?x) (q ?x))))
               (define (problem p) (:domain d)
                 (:objects a b c d e f g h i j k l m n o r s t) (:init) (:goal (done)))",
        grounded: Expected::Error("alternatives"),
        lifted: Expected::Error("quantified precondition"),
    },
    Case {
        name: "cost read from a fluent that another action changes",
        pddl: "(define (domain d) (:requirements :strips :action-costs :numeric-fluents)
                 (:predicates (mid) (done)) (:functions (total-cost) (fuel))
                 (:action burn :parameters () :precondition ()
                   :effect (and (mid) (increase (fuel) 9)))
                 (:action go :parameters () :precondition (mid)
                   :effect (and (done) (increase (total-cost) (fuel)))))
               (define (problem p) (:domain d) (:init (= (fuel) 1) (= (total-cost) 0))
                 (:goal (done)) (:metric minimize (total-cost)))",
        grounded: Expected::Error("action cost from `fuel`, which action `burn` changes"),
        lifted: Expected::Error("action cost from `fuel`, which action `burn` changes"),
    },
    Case {
        name: "total-cost assigned inside a conditional effect",
        pddl: "(define (domain d) (:requirements :adl :action-costs :numeric-fluents)
                 (:predicates (done)) (:functions (total-cost))
                 (:action go :parameters () :precondition ()
                   :effect (and (done) (when (not (done)) (assign (total-cost) 7)))))
               (define (problem p) (:domain d) (:init (= (total-cost) 0)) (:goal (done))
                 (:metric minimize (total-cost)))",
        grounded: Expected::Error("change of `total-cost` other than `increase`"),
        lifted: Expected::Error("change of `total-cost` other than `increase`"),
    },
    Case {
        name: "change of a numeric fluent nothing reads",
        pddl: "(define (domain d) (:requirements :strips :numeric-fluents)
                 (:predicates (done)) (:functions (fuel))
                 (:action go :parameters () :precondition ()
                   :effect (and (done) (decrease (fuel) 1))))
               (define (problem p) (:domain d) (:init (= (fuel) 1)) (:goal (done)))",
        grounded: Expected::Plan(&["go"]),
        lifted: Expected::Plan(&["go"]),
    },
    Case {
        name: "imply over static and fluent atoms for many objects",
        pddl: "(define (domain d) (:requirements :adl)
                 (:predicates (needed ?x) (got ?x) (done))
                 (:action get :parameters (?x) :precondition (needed ?x) :effect (got ?x))
                 (:action fin :parameters ()
                   :precondition (forall (?x) (imply (needed ?x) (got ?x))) :effect (done)))
               (define (problem p) (:domain d)
                 (:objects a b c e f g h i j k l m n o q r s t u v)
                 (:init (needed c)) (:goal (done)))",
        grounded: Expected::Plan(&["get(c)", "fin"]),
        lifted: Expected::Error("quantified precondition"),
    },
    Case {
        name: "imply with a true premise and a false conclusion",
        pddl: "(define (domain d) (:requirements :adl) (:predicates (a) (b) (done))
                 (:action fin :parameters () :precondition (imply (a) (b)) :effect (done))
                 (:action noop :parameters () :precondition (b) :effect (and (a) (b))))
               (define (problem p) (:domain d) (:init (a)) (:goal (done)))",
        grounded: Expected::Unsolvable,
        lifted: Expected::Unsolvable,
    },
    Case {
        name: "negated conjunction",
        pddl: "(define (domain d) (:requirements :adl) (:predicates (a) (b) (done))
                 (:action fin :parameters () :precondition (not (and (a) (b))) :effect (done))
                 (:action drop :parameters () :precondition (b) :effect (not (b))))
               (define (problem p) (:domain d) (:init (a) (b)) (:goal (done)))",
        grounded: Expected::Plan(&["drop", "fin"]),
        lifted: Expected::Plan(&["drop", "fin"]),
    },
    Case {
        name: "negated exists",
        pddl: "(define (domain d) (:requirements :adl) (:predicates (bad ?x) (done))
                 (:action fin :parameters () :precondition (not (exists (?x) (bad ?x)))
                   :effect (done))
                 (:action fix :parameters (?x) :precondition (bad ?x) :effect (not (bad ?x))))
               (define (problem p) (:domain d) (:objects a b) (:init (bad b)) (:goal (done)))",
        grounded: Expected::Plan(&["fix(b)", "fin"]),
        lifted: Expected::Error("quantified precondition"),
    },
    Case {
        name: "action whose cost is undefined for some arguments",
        pddl: "(define (domain d) (:requirements :strips :action-costs)
                 (:predicates (at ?x)) (:functions (dist ?a ?b) (total-cost))
                 (:action go :parameters (?a ?b) :precondition (at ?a)
                   :effect (and (not (at ?a)) (at ?b) (increase (total-cost) (dist ?a ?b)))))
               (define (problem p) (:domain d) (:objects s m t)
                 (:init (at s) (= (dist s m) 1) (= (dist m t) 1) (= (total-cost) 0))
                 (:goal (at t)) (:metric minimize (total-cost)))",
        grounded: Expected::Plan(&["go(s,m)", "go(m,t)"]),
        lifted: Expected::Error("numeric fluent"),
    },
];

/// Solves `pddl` with `kind` and returns the outcome or the error.
fn solve(pddl: &str, kind: PlannerKind) -> Result<SearchOutcome, MiniplanError> {
    let (domain, problem) = load_combined_str(pddl)?;
    let mut choice = PlannerChoice::new(kind);
    choice
        .config
        .opts
        .insert("heuristic".to_owned(), "hmax".to_owned());

    Solver::new().solve_pddl(&domain, &problem, &choice, &SearchLimits::default())
}

/// Panics unless `outcome` is what `expected` describes.
fn check(name: &str, outcome: Result<SearchOutcome, MiniplanError>, expected: &Expected) {
    match (outcome, expected) {
        (Ok(SearchOutcome::Plan(plan, _)), Expected::Plan(steps)) => {
            let names: Vec<&str> = plan.steps.iter().map(|s| s.op_name.as_str()).collect();
            assert_eq!(&names, steps, "{name}");
        }
        (Ok(SearchOutcome::Unsolvable(_)), Expected::Unsolvable) => {}
        (Err(err), Expected::Error(text)) => {
            assert!(err.to_string().contains(text), "{name}: {err}");
        }
        (outcome, expected) => panic!("{name}: expected {expected:?}, got {outcome:?}"),
    }
}

/// The grounded planner reads every case as PDDL defines it.
#[test]
fn grounded_planner_reads_pddl_exactly() {
    for case in CASES {
        check(
            case.name,
            solve(case.pddl, PlannerKind::Astar),
            &case.grounded,
        );
    }
}

/// The lifted planner solves the cases it supports and rejects the others.
#[test]
fn lifted_planner_reads_pddl_exactly() {
    for case in CASES {
        check(
            case.name,
            solve(case.pddl, PlannerKind::LiftedBfs),
            &case.lifted,
        );
    }
}
