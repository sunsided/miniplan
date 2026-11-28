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

; 7x7 floor, 3 robots on the bottom row, 5 crates in the upper half, docks along
; the top row (crate i goes to column i mod 7).
(define (problem warehouse)
    (:domain warehouse)
    (:objects r0 r1 r2 - robot
              k0 k1 k2 k3 k4 - crate
              c0-0 c1-0 c2-0 c3-0 c4-0 c5-0 c6-0 c0-1 c1-1 c2-1
        c3-1 c4-1 c5-1 c6-1 c0-2 c1-2 c2-2 c3-2 c4-2 c5-2
        c6-2 c0-3 c1-3 c2-3 c3-3 c4-3 c5-3 c6-3 c0-4 c1-4
        c2-4 c3-4 c4-4 c5-4 c6-4 c0-5 c1-5 c2-5 c3-5 c4-5
        c5-5 c6-5 c0-6 c1-6 c2-6 c3-6 c4-6 c5-6 c6-6 - cell)
    (:init
        (robot-at r0 c0-0) (occupied c0-0) (robot-at r1 c2-0) (occupied c2-0)
        (robot-at r2 c4-0) (occupied c4-0) (crate-at k0 c1-3) (crate-at k1 c4-5)
        (crate-at k2 c0-3) (crate-at k3 c3-5) (crate-at k4 c6-3)
        (adjacent c0-0 c1-0) (adjacent c0-0 c0-1) (adjacent c1-0 c2-0) (adjacent c1-0 c0-0)
        (adjacent c1-0 c1-1) (adjacent c2-0 c3-0) (adjacent c2-0 c1-0) (adjacent c2-0 c2-1)
        (adjacent c3-0 c4-0) (adjacent c3-0 c2-0) (adjacent c3-0 c3-1) (adjacent c4-0 c5-0)
        (adjacent c4-0 c3-0) (adjacent c4-0 c4-1) (adjacent c5-0 c6-0) (adjacent c5-0 c4-0)
        (adjacent c5-0 c5-1) (adjacent c6-0 c5-0) (adjacent c6-0 c6-1) (adjacent c0-1 c1-1)
        (adjacent c0-1 c0-2) (adjacent c0-1 c0-0) (adjacent c1-1 c2-1) (adjacent c1-1 c0-1)
        (adjacent c1-1 c1-2) (adjacent c1-1 c1-0) (adjacent c2-1 c3-1) (adjacent c2-1 c1-1)
        (adjacent c2-1 c2-2) (adjacent c2-1 c2-0) (adjacent c3-1 c4-1) (adjacent c3-1 c2-1)
        (adjacent c3-1 c3-2) (adjacent c3-1 c3-0) (adjacent c4-1 c5-1) (adjacent c4-1 c3-1)
        (adjacent c4-1 c4-2) (adjacent c4-1 c4-0) (adjacent c5-1 c6-1) (adjacent c5-1 c4-1)
        (adjacent c5-1 c5-2) (adjacent c5-1 c5-0) (adjacent c6-1 c5-1) (adjacent c6-1 c6-2)
        (adjacent c6-1 c6-0) (adjacent c0-2 c1-2) (adjacent c0-2 c0-3) (adjacent c0-2 c0-1)
        (adjacent c1-2 c2-2) (adjacent c1-2 c0-2) (adjacent c1-2 c1-3) (adjacent c1-2 c1-1)
        (adjacent c2-2 c3-2) (adjacent c2-2 c1-2) (adjacent c2-2 c2-3) (adjacent c2-2 c2-1)
        (adjacent c3-2 c4-2) (adjacent c3-2 c2-2) (adjacent c3-2 c3-3) (adjacent c3-2 c3-1)
        (adjacent c4-2 c5-2) (adjacent c4-2 c3-2) (adjacent c4-2 c4-3) (adjacent c4-2 c4-1)
        (adjacent c5-2 c6-2) (adjacent c5-2 c4-2) (adjacent c5-2 c5-3) (adjacent c5-2 c5-1)
        (adjacent c6-2 c5-2) (adjacent c6-2 c6-3) (adjacent c6-2 c6-1) (adjacent c0-3 c1-3)
        (adjacent c0-3 c0-4) (adjacent c0-3 c0-2) (adjacent c1-3 c2-3) (adjacent c1-3 c0-3)
        (adjacent c1-3 c1-4) (adjacent c1-3 c1-2) (adjacent c2-3 c3-3) (adjacent c2-3 c1-3)
        (adjacent c2-3 c2-4) (adjacent c2-3 c2-2) (adjacent c3-3 c4-3) (adjacent c3-3 c2-3)
        (adjacent c3-3 c3-4) (adjacent c3-3 c3-2) (adjacent c4-3 c5-3) (adjacent c4-3 c3-3)
        (adjacent c4-3 c4-4) (adjacent c4-3 c4-2) (adjacent c5-3 c6-3) (adjacent c5-3 c4-3)
        (adjacent c5-3 c5-4) (adjacent c5-3 c5-2) (adjacent c6-3 c5-3) (adjacent c6-3 c6-4)
        (adjacent c6-3 c6-2) (adjacent c0-4 c1-4) (adjacent c0-4 c0-5) (adjacent c0-4 c0-3)
        (adjacent c1-4 c2-4) (adjacent c1-4 c0-4) (adjacent c1-4 c1-5) (adjacent c1-4 c1-3)
        (adjacent c2-4 c3-4) (adjacent c2-4 c1-4) (adjacent c2-4 c2-5) (adjacent c2-4 c2-3)
        (adjacent c3-4 c4-4) (adjacent c3-4 c2-4) (adjacent c3-4 c3-5) (adjacent c3-4 c3-3)
        (adjacent c4-4 c5-4) (adjacent c4-4 c3-4) (adjacent c4-4 c4-5) (adjacent c4-4 c4-3)
        (adjacent c5-4 c6-4) (adjacent c5-4 c4-4) (adjacent c5-4 c5-5) (adjacent c5-4 c5-3)
        (adjacent c6-4 c5-4) (adjacent c6-4 c6-5) (adjacent c6-4 c6-3) (adjacent c0-5 c1-5)
        (adjacent c0-5 c0-6) (adjacent c0-5 c0-4) (adjacent c1-5 c2-5) (adjacent c1-5 c0-5)
        (adjacent c1-5 c1-6) (adjacent c1-5 c1-4) (adjacent c2-5 c3-5) (adjacent c2-5 c1-5)
        (adjacent c2-5 c2-6) (adjacent c2-5 c2-4) (adjacent c3-5 c4-5) (adjacent c3-5 c2-5)
        (adjacent c3-5 c3-6) (adjacent c3-5 c3-4) (adjacent c4-5 c5-5) (adjacent c4-5 c3-5)
        (adjacent c4-5 c4-6) (adjacent c4-5 c4-4) (adjacent c5-5 c6-5) (adjacent c5-5 c4-5)
        (adjacent c5-5 c5-6) (adjacent c5-5 c5-4) (adjacent c6-5 c5-5) (adjacent c6-5 c6-6)
        (adjacent c6-5 c6-4) (adjacent c0-6 c1-6) (adjacent c0-6 c0-5) (adjacent c1-6 c2-6)
        (adjacent c1-6 c0-6) (adjacent c1-6 c1-5) (adjacent c2-6 c3-6) (adjacent c2-6 c1-6)
        (adjacent c2-6 c2-5) (adjacent c3-6 c4-6) (adjacent c3-6 c2-6) (adjacent c3-6 c3-5)
        (adjacent c4-6 c5-6) (adjacent c4-6 c3-6) (adjacent c4-6 c4-5) (adjacent c5-6 c6-6)
        (adjacent c5-6 c4-6) (adjacent c5-6 c5-5) (adjacent c6-6 c5-6) (adjacent c6-6 c6-5))
    (:goal (and (crate-at k0 c0-6) (crate-at k1 c1-6) (crate-at k2 c2-6) (crate-at k3 c3-6)
        (crate-at k4 c4-6)))
)
