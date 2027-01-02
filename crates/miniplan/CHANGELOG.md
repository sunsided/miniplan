# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.0](https://github.com/sunsided/miniplan/compare/v0.6.0...v0.7.0) - 2027-01-02

### Added

- Support numeric conditions and effects
- Support derived predicates that actions change
- Add a parallel portfolio of optimal planners
- Add a decoupled search planner
- Add a symbolic search planner
- Add saturated cost partitioning over mutex groups
- Add the LM-cut heuristic and let A* reopen states
- Support `imply`, negated formulas and partly defined costs
- Add plan validation and a competition benchmark runner

### Changed

- Keep fluents that cancel out in linear comparisons
- Test that proofs and symbolic search reject axioms
- Document what the portfolio's node budget counts
- Hold the symbolic planner to its time limit
- Let PlannerKind grow without breaking callers
- Test how constants leave a SAS+ task
- Reject impossible degrees when writing definitions
- Write proof formulas without reification shorthands
- Prove optimal costs and unsolvability for VeriPB
- Name grounding in the README entry for --max-memory
- Apply the memory limit to grounding and lifting
- Describe A* node costs and list LM-cut as admissible

### Fixed

- Correct the docs on lifted support for negated formulas

## [0.6.0](https://github.com/sunsided/miniplan/compare/v0.5.1...v0.6.0) - 2026-12-30

### Changed

- Reject action costs that change along the plan
- Bound the partial-order planner in its property tests
- Bound the partial-order planner in its property tests
- Explain why relaxed costs are never NaN
- Index the task once per search for the relaxed heuristics
- Find applicable operators through an index ([#52](https://github.com/sunsided/miniplan/pull/52))
- Check static preconditions while binding parameters ([#53](https://github.com/sunsided/miniplan/pull/53))
- Count effect conditions in the relaxed plans of h^FF ([#51](https://github.com/sunsided/miniplan/pull/51))
- State what StaticGuards::admit expects from its caller
- Accept facts outside the task in the successor index
- Check static preconditions while binding parameters
- Find applicable operators through an index
- Count effect conditions in the relaxed plans of h^FF

### Fixed

- Fix CLI exit codes, IPC output and hidden TUI errors
- Fix wrong answers from unread PDDL and unbounded grounding
- Correct the operator counts and timings for lifted planning

## [0.5.1](https://github.com/sunsided/miniplan/compare/v0.5.0...v0.5.1) - 2026-12-28

### Changed

- Point the homepage to planningandsearch.rs

### Fixed

- Fix the clippy lints of Rust 1.101
- Fix the join-order doc on Schema

## [0.5.0](https://github.com/sunsided/miniplan/compare/v0.4.1...v0.5.0) - 2026-11-28

### Changed

- Reject metrics other than minimizing total-cost
- Read quantifiers, `when` disjunctions and fluent costs exactly
- Lower-case PDDL sources before parsing

### Removed

- Remove unused capabilities, heuristic registry and preferred_ops

## [0.4.1](https://github.com/sunsided/miniplan/compare/v0.4.0...v0.4.1) - 2026-11-28

### Changed

- Count only removed facts in regression and backward costs
- Apply deletes before adds, as PDDL does
- Pin the memory limit's unit with a test
- Check the memory budget on a counter rather than a residue
- Pass planner options from the CLI with -O KEY=VALUE
- Enforce the memory limit of SearchLimits
- Rate relaxed-unreachable states as dead ends under h^FF

## [0.4.0](https://github.com/sunsided/miniplan/compare/v0.3.0...v0.4.0) - 2026-11-28

### Added

- Add warehouse and large logistics examples for lifted planning
- Add lifted planners on the heuristic-search and width-search crates
- Add a lifted task model and successor generator
- Add the partial-order planner pop
- Add partial orders to plans

### Changed

- Explain why the partial-order example needs only one pass
- Show partial-order plans in the examples
- Make the scrambled eight puzzle solvable again
- Document how far a search can overrun its time budget
- State the lifted join invariants the relaxed costs rely on
- Document and benchmark the lifted planners
- Make plan step operator ids optional
- Keep partial plans unchanged when an ordering is refused
- Rank negative open conditions by their cheapest deleter
- Document why the relaxed exploration's sweep cap is safe
- Benchmark the bidirectional heuristic planners
- Keep built-in heuristic names and constructors in one table
- Pin the NBS/BAE* open-list regression in a fixed test
- Make NBS and BAE* optimal with admissible heuristics
- Reject action costs that are not whole numbers
- Count generated nodes in BibfsUc
- Honor the chosen heuristic in astar and gbfs

### Fixed

- Fix equality handling in grounded preconditions

### Removed

- Drop conditional effects whose condition can never hold

## [0.3.0](https://github.com/sunsided/miniplan/compare/v0.2.0...v0.3.0) - 2026-11-22

### Added

- Add registry and file-loading tests
- Add strict workspace lint table
- Add release-plz, crates.io publishing and release binaries
- Add codecov and MSRV badges and README sections
- Add criterion search benchmarks
- Add plan-validity property tests
- Add REUSE licensing metadata and license texts
- Add cargo-deny, typos and MSRV 1.88

### Changed

- Read the total-cost function in any case
- Reject PDDL+ processes and events when grounding
- Move to pddl 0.5
- Link the crate to its page on the planning and search site ([#29](https://github.com/sunsided/miniplan/pull/29))
- Link the crate to its page on the planning and search site
- Describe the released scope and audience in the README
- Tighten TUI tests and lint scripts
- Render library mermaid diagrams on docs.rs
- Check given names when loading two files
- Locate the CLI binary at compile time in TUI smoke tests
- Document and lint-clean the search module
- Document and lint-clean grounding, heuristics and task model
- Apply mechanical pedantic clippy fixes
- Replace tui/mod.rs with tui.rs
- Doctest the README examples
- Apply rustfmt to new tests
- Stop BiDij once forward search is exhausted
- Move integration tests into tests/it

### Fixed

- Fix BibfsUc looping forever on unreachable goals

### Removed

- Remove unused interner and grounding helpers
