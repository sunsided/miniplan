; Logistics, scaled up: 5 cities of 8 locations each, one truck per city, 10 packages.
; Every package starts at its city's first location and goes to another location of the
; same city. Same domain as logistics.pddl. Big enough that grounding every typed binding
; dominates the run time, which is where the lifted planners (`lifted-*`) pay off.
(define (domain logistics)
    (:requirements :strips :typing)
    (:types truck package city location)
    (:predicates (at ?obj - (either truck package) ?loc - location)
                 (in ?pkg - package ?truck - truck)
                 (loc-at ?loc - location ?city - city))

    (:action drive-truck
        :parameters (?truck - truck ?loc-from ?loc-to - location ?city - city)
        :precondition (and (at ?truck ?loc-from) (loc-at ?loc-from ?city) (loc-at ?loc-to ?city))
        :effect (and (at ?truck ?loc-to) (not (at ?truck ?loc-from))))

    (:action fly-airplane
        :parameters (?plane - truck ?loc-from ?loc-to - location)
        :precondition (at ?plane ?loc-from)
        :effect (and (at ?plane ?loc-to) (not (at ?plane ?loc-from))))

    (:action load-truck
        :parameters (?pkg - package ?truck - truck ?loc - location)
        :precondition (and (at ?pkg ?loc) (at ?truck ?loc))
        :effect (and (in ?pkg ?truck) (not (at ?pkg ?loc))))

    (:action unload-truck
        :parameters (?pkg - package ?truck - truck ?loc - location)
        :precondition (and (in ?pkg ?truck) (at ?truck ?loc))
        :effect (and (at ?pkg ?loc) (not (in ?pkg ?truck))))
)

(define (problem logistics-large)
    (:domain logistics)
    (:objects l0-0 l0-1 l0-2 l0-3 l0-4 l0-5 l0-6 l0-7
              l1-0 l1-1 l1-2 l1-3 l1-4 l1-5 l1-6 l1-7
              l2-0 l2-1 l2-2 l2-3 l2-4 l2-5 l2-6 l2-7
              l3-0 l3-1 l3-2 l3-3 l3-4 l3-5 l3-6 l3-7
              l4-0 l4-1 l4-2 l4-3 l4-4 l4-5 l4-6 l4-7 - location
              c0 c1 c2 c3 c4 - city
              t0 t1 t2 t3 t4 - truck
              p0 p1 p2 p3 p4 p5 p6 p7 p8 p9 - package)
    (:init
        (at t0 l0-0) (at t1 l1-0) (at t2 l2-0) (at t3 l3-0)
        (at t4 l4-0) (loc-at l0-0 c0) (loc-at l0-1 c0) (loc-at l0-2 c0)
        (loc-at l0-3 c0) (loc-at l0-4 c0) (loc-at l0-5 c0) (loc-at l0-6 c0)
        (loc-at l0-7 c0) (loc-at l1-0 c1) (loc-at l1-1 c1) (loc-at l1-2 c1)
        (loc-at l1-3 c1) (loc-at l1-4 c1) (loc-at l1-5 c1) (loc-at l1-6 c1)
        (loc-at l1-7 c1) (loc-at l2-0 c2) (loc-at l2-1 c2) (loc-at l2-2 c2)
        (loc-at l2-3 c2) (loc-at l2-4 c2) (loc-at l2-5 c2) (loc-at l2-6 c2)
        (loc-at l2-7 c2) (loc-at l3-0 c3) (loc-at l3-1 c3) (loc-at l3-2 c3)
        (loc-at l3-3 c3) (loc-at l3-4 c3) (loc-at l3-5 c3) (loc-at l3-6 c3)
        (loc-at l3-7 c3) (loc-at l4-0 c4) (loc-at l4-1 c4) (loc-at l4-2 c4)
        (loc-at l4-3 c4) (loc-at l4-4 c4) (loc-at l4-5 c4) (loc-at l4-6 c4)
        (loc-at l4-7 c4) (at p0 l0-0) (at p1 l1-0) (at p2 l2-0)
        (at p3 l3-0) (at p4 l4-0) (at p5 l0-0) (at p6 l1-0)
        (at p7 l2-0) (at p8 l3-0) (at p9 l4-0))
    (:goal (and
        (at p0 l0-1) (at p1 l1-2) (at p2 l2-3) (at p3 l3-4)
        (at p4 l4-5) (at p5 l0-6) (at p6 l1-7) (at p7 l2-1)
        (at p8 l3-2) (at p9 l4-3)))
)
