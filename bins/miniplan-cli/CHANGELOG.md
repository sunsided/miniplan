# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.7.0](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.6.0...miniplan-cli-v0.7.0) - 2027-01-02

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

- Hold the symbolic planner to its time limit
- Prove optimal costs and unsolvability for VeriPB
- Name grounding in the README entry for --max-memory
- Apply the memory limit to grounding and lifting

### Fixed

- Correct the docs on lifted support for negated formulas

## [0.6.0](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.5.1...miniplan-cli-v0.6.0) - 2026-12-30

### Changed

- Index the task once per search for the relaxed heuristics

### Fixed

- Fix CLI exit codes, IPC output and hidden TUI errors
- Correct the operator counts and timings for lifted planning

## [0.5.1](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.5.0...miniplan-cli-v0.5.1) - 2026-12-28

### Changed

- Point the homepage to planningandsearch.rs

## [0.5.0](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.4.1...miniplan-cli-v0.5.0) - 2026-11-28

### Changed

- Keep the TUI from stacking solver threads
- Read quantifiers, `when` disjunctions and fluent costs exactly

### Removed

- Remove unused capabilities, heuristic registry and preferred_ops

## [0.4.1](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.4.0...miniplan-cli-v0.4.1) - 2026-11-28

### Changed

- Check the memory budget on a counter rather than a residue
- Pass planner options from the CLI with -O KEY=VALUE
- Enforce the memory limit of SearchLimits
- Rate relaxed-unreachable states as dead ends under h^FF

## [0.4.0](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.3.0...miniplan-cli-v0.4.0) - 2026-11-28

### Added

- Add warehouse and large logistics examples for lifted planning
- Add the partial-order planner pop
- Add partial orders to plans

### Changed

- Explain why the partial-order example needs only one pass
- Show partial-order plans in the examples
- Document and benchmark the lifted planners
- Offer the lifted planners in the CLI and TUI
- Make plan step operator ids optional
- Keep r and w working after tabbing out of a TUI field
- Honor the chosen heuristic in astar and gbfs
- Fit the TUI flash message into narrow terminals
- Type r and w into a TUI field while editing it
- Write CLI logs to stderr

## [0.3.0](https://github.com/sunsided/miniplan/compare/miniplan-cli-v0.2.0...miniplan-cli-v0.3.0) - 2026-11-22

### Added

- Add TUI state and render tests
- Add strict workspace lint table
- Add release-plz, crates.io publishing and release binaries
- Add codecov and MSRV badges and README sections
- Add REUSE licensing metadata and license texts
- Add cargo-deny, typos and MSRV 1.88

### Changed

- Link the crate to its page on the planning and search site ([#29](https://github.com/sunsided/miniplan/pull/29))
- Link the crate to its page on the planning and search site
- Describe the released scope and audience in the README
- Tighten TUI tests and lint scripts
- Cover plan output formats and CLI error paths
- Locate the CLI binary at compile time in TUI smoke tests
- Document and lint-clean the miniplan CLI
- Apply mechanical pedantic clippy fixes
- Doctest the README examples
- Apply rustfmt to new tests
- Move integration tests into tests/it
- Replace humantime with a small duration parser

### Fixed

- Fix TUI Delete key panic on multi-byte input
