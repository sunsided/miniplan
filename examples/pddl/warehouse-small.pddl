; Warehouse domain: robots drive on a grid of floor cells, pick up crates and drop them
; at dock cells. Two robots can't share a cell, and a robot carries one crate at a time.
; Requires :typing and :negative-preconditions.
(define (domain warehouse)
    (:requirements :strips :typing :negative-preconditions)
    (:types robot crate cell)
    (:predicates (robot-at ?r - robot ?c - cell)
                 (crate-at ?k - crate ?c - cell)
                 (holding ?r - robot ?k - crate)
                 (loaded ?r - robot)
                 (occupied ?c - cell)
                 (adjacent ?from ?to - cell))

    (:action drive
        :parameters (?r - robot ?from ?to - cell)
        :precondition (and (robot-at ?r ?from) (adjacent ?from ?to) (not (occupied ?to)))
        :effect (and (robot-at ?r ?to) (occupied ?to)
                     (not (robot-at ?r ?from)) (not (occupied ?from))))

    (:action pick-up
        :parameters (?r - robot ?k - crate ?c - cell)
        :precondition (and (robot-at ?r ?c) (crate-at ?k ?c) (not (loaded ?r)))
        :effect (and (holding ?r ?k) (loaded ?r) (not (crate-at ?k ?c))))

    (:action put-down
        :parameters (?r - robot ?k - crate ?c - cell)
        :precondition (and (robot-at ?r ?c) (holding ?r ?k))
        :effect (and (crate-at ?k ?c) (not (holding ?r ?k)) (not (loaded ?r))))
)

; 4x4 floor, 2 robots on the bottom row, 3 crates in the upper half, docks along
; the top row (crate i goes to column i mod 4).
(define (problem warehouse-small)
    (:domain warehouse)
    (:objects r0 r1 - robot
              k0 k1 k2 - crate
              c0-0 c1-0 c2-0 c3-0 c0-1 c1-1 c2-1 c3-1 c0-2 c1-2
        c2-2 c3-2 c0-3 c1-3 c2-3 c3-3 - cell)
    (:init
        (robot-at r0 c0-0) (occupied c0-0) (robot-at r1 c2-0) (occupied c2-0)
        (crate-at k0 c1-2) (crate-at k1 c0-2) (crate-at k2 c3-2)
        (adjacent c0-0 c1-0) (adjacent c0-0 c0-1) (adjacent c1-0 c2-0) (adjacent c1-0 c0-0)
        (adjacent c1-0 c1-1) (adjacent c2-0 c3-0) (adjacent c2-0 c1-0) (adjacent c2-0 c2-1)
        (adjacent c3-0 c2-0) (adjacent c3-0 c3-1) (adjacent c0-1 c1-1) (adjacent c0-1 c0-2)
        (adjacent c0-1 c0-0) (adjacent c1-1 c2-1) (adjacent c1-1 c0-1) (adjacent c1-1 c1-2)
        (adjacent c1-1 c1-0) (adjacent c2-1 c3-1) (adjacent c2-1 c1-1) (adjacent c2-1 c2-2)
        (adjacent c2-1 c2-0) (adjacent c3-1 c2-1) (adjacent c3-1 c3-2) (adjacent c3-1 c3-0)
        (adjacent c0-2 c1-2) (adjacent c0-2 c0-3) (adjacent c0-2 c0-1) (adjacent c1-2 c2-2)
        (adjacent c1-2 c0-2) (adjacent c1-2 c1-3) (adjacent c1-2 c1-1) (adjacent c2-2 c3-2)
        (adjacent c2-2 c1-2) (adjacent c2-2 c2-3) (adjacent c2-2 c2-1) (adjacent c3-2 c2-2)
        (adjacent c3-2 c3-3) (adjacent c3-2 c3-1) (adjacent c0-3 c1-3) (adjacent c0-3 c0-2)
        (adjacent c1-3 c2-3) (adjacent c1-3 c0-3) (adjacent c1-3 c1-2) (adjacent c2-3 c3-3)
        (adjacent c2-3 c1-3) (adjacent c2-3 c2-2) (adjacent c3-3 c2-3) (adjacent c3-3 c3-2))
    (:goal (and (crate-at k0 c0-3) (crate-at k1 c1-3) (crate-at k2 c2-3)))
)
