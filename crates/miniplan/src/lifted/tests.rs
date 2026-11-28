//! Unit tests for the lifted translation and successor generation.

use super::*;
use crate::error::MiniplanError;
use crate::pddl_io::load_combined_str;

/// Lifts the combined domain-and-problem source `src`.
fn lift_src(src: &str) -> Result<LiftedTask, MiniplanError> {
    let (domain, problem) = load_combined_str(src).expect("source parses");

    lift(&domain, &problem)
}

/// The names of the actions applicable in the initial state, sorted.
fn initial_actions(task: &LiftedTask) -> Vec<String> {
    let mut names = Vec::new();
    task.for_each_applicable(&task.init, |action, _| {
        names.push(task.action_name(&action));
    });
    names.sort();
    names
}

/// A tiny domain with an inequality, a constant, a negative precondition, a free parameter
/// and a disjunction.
const ROOMS: &str = "
(define (domain rooms)
    (:requirements :strips :typing :equality :negative-preconditions :disjunctive-preconditions)
    (:types room)
    (:constants hall - room)
    (:predicates (at ?r - room) (locked ?r - room) (lit ?r - room) (adjacent ?a ?b - room))
    (:action go
        :parameters (?from ?to - room)
        :precondition (and (at ?from) (not (= ?from ?to)) (not (locked ?to)))
        :effect (and (at ?to) (not (at ?from))))
    (:action light
        :parameters (?r - room)
        :precondition (or (at ?r) (adjacent hall ?r))
        :effect (lit ?r))
    (:action flicker
        :parameters (?r - room)
        :precondition (at hall)
        :effect (and (lit ?r) (not (lit ?r)))))
(define (problem rooms-1) (:domain rooms)
    (:objects a b - room)
    (:init (at hall) (locked b) (adjacent hall a))
    (:goal (and (lit a) (at a))))
";

/// Inequality, negative preconditions, constants and disjunction instantiate as the
/// grounder would.
#[test]
fn applicable_actions_respect_every_precondition_kind() {
    let task = lift_src(ROOMS).expect("lifts");

    assert_eq!(
        initial_actions(&task),
        [
            "flicker(a)",
            "flicker(b)",
            "flicker(hall)",
            "go(hall,a)",
            "light(a)",
            "light(hall)",
        ]
    );
}

/// `adjacent` is never changed by an action, so it is static and stays out of the state.
#[test]
fn static_predicates_live_in_the_task() {
    let task = lift_src(ROOMS).expect("lifts");
    let adjacent = task
        .predicates
        .iter()
        .position(|p| p.name == "adjacent")
        .unwrap();

    assert!(!task.predicates[adjacent].fluent);
    assert_eq!(task.init.relation(adjacent), []);
    assert_eq!(task.static_facts.relation(adjacent).len(), 1);
}

/// Deletes are applied before adds, as in PDDL, so `flicker` leaves its room lit.
#[test]
fn add_wins_over_delete() {
    let task = lift_src(ROOMS).expect("lifts");
    let lit = task
        .predicates
        .iter()
        .position(|p| p.name == "lit")
        .unwrap();
    let mut flicker = None;
    task.for_each_applicable(&task.init, |action, _| {
        if task.action_name(&action) == "flicker(a)" {
            flicker = Some(action);
        }
    });

    let next = task.apply(&task.init, &flicker.expect("flicker(a) applies"));

    assert!(next.contains(lit, &[a_id(&task)]));
}

/// The goal counts unsatisfied literals.
#[test]
fn goal_counts_unsatisfied_literals() {
    let task = lift_src(ROOMS).expect("lifts");

    assert_eq!(task.unsatisfied_goals(&task.init), 2);
    assert!(!task.is_goal(&task.init));
}

/// Features the lifted translation does not cover are rejected, not misread.
#[test]
fn unsupported_features_are_rejected() {
    let quantified = "
(define (domain q) (:requirements :strips :existential-preconditions)
    (:predicates (p ?x) (q))
    (:action a :parameters () :precondition (exists (?x) (p ?x)) :effect (q)))
(define (problem q1) (:domain q) (:objects o) (:init (p o)) (:goal (q)))";
    let conditional = "
(define (domain c) (:requirements :strips :conditional-effects)
    (:predicates (p) (q))
    (:action a :parameters () :precondition (p) :effect (when (p) (q))))
(define (problem c1) (:domain c) (:init (p)) (:goal (q)))";

    for src in [quantified, conditional] {
        assert!(
            matches!(lift_src(src), Err(MiniplanError::Unsupported(_))),
            "{src}"
        );
    }
}

/// A fully ground positive atom binds no parameter; the free parameters range over their
/// type and the negative atom is checked on every complete binding.
#[test]
fn negative_atom_over_free_parameters_is_checked_per_binding() {
    let task = lift_src(
        "(define (domain g) (:requirements :strips :negative-preconditions)
           (:predicates (p ?x ?y) (done))
           (:action a :parameters (?x ?y)
              :precondition (and (p a b) (not (p ?x ?y)))
              :effect (done)))
         (define (problem g1) (:domain g) (:objects a b) (:init (p a b)) (:goal (done)))",
    )
    .expect("lifts");

    assert_eq!(initial_actions(&task), ["a(a,a)", "a(b,a)", "a(b,b)"]);
}

/// The object id of `a`.
fn a_id(task: &LiftedTask) -> ObjectId {
    let index = task
        .objects
        .iter()
        .position(|o| o.name == "a")
        .expect("object a");

    ObjectId::try_from(index).expect("ids fit u32")
}
