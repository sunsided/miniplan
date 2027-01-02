# miniplan

A PDDL planner library built around the [`pddl`](https://github.com/sunsided/pddl-rs) crate.

[![CI](https://img.shields.io/github/actions/workflow/status/sunsided/miniplan/ci.yml?branch=main&label=CI)](https://github.com/sunsided/miniplan/actions/workflows/ci.yml)
[![Crates.io](https://img.shields.io/crates/v/miniplan)](https://crates.io/crates/miniplan)
[![Crates.io](https://img.shields.io/crates/v/miniplan-cli)](https://crates.io/crates/miniplan-cli)
[![docs.rs](https://img.shields.io/docsrs/miniplan)](https://docs.rs/miniplan)
[![codecov](https://codecov.io/gh/sunsided/miniplan/graph/badge.svg)](https://codecov.io/gh/sunsided/miniplan)
[![MSRV](https://img.shields.io/crates/msrv/miniplan)](https://crates.io/crates/miniplan)
[![License](https://img.shields.io/badge/license-EUPL--1.2-blue)](https://spdx.org/licenses/EUPL-1.2.html)
![Rust Edition](https://img.shields.io/badge/edition-2024-orange?logo=rust)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)
<!-- [![GitHub Stars](https://img.shields.io/github/stars/sunsided/miniplan?style=social)](https://github.com/sunsided/miniplan) -->

**miniplan** is a classical PDDL planner that you can use as a Rust library or as the `miniplan` command-line tool. It reads PDDL with the [`pddl`](https://github.com/sunsided/pddl-rs) crate, grounds the task into a compact bitset representation and searches it with breadth-first search, A*, greedy best-first search or one of four bidirectional searches (bidirectional Dijkstra and BFS, NBS and BAE*), or in plan space with a partial-order causal-link planner, guided by h^FF, h^add, h^max or the goal count. Its lifted planners skip grounding altogether: they generate each state's successors from the action schemas, which pays off on tasks with many objects, and run breadth-first, greedy best-first, A* and width-based search (IW, SIW, BFWS) from the [`heuristic-search`](https://github.com/sunsided/heuristic-search) and [`width-search`](https://github.com/sunsided/width-search) crates. It handles STRIPS with typing, negative preconditions, quantified preconditions and goals, conditional and quantified effects, disjunctive preconditions, derived predicates and action costs from numeric fluents (but not disjunctive goals), and writes plans as plain text, in IPC format or as JSON. The CLI also has an interactive terminal UI for trying planners on a problem.

## Who this is for

- Students and engineers learning classical planning, who want a planner small enough to read end to end, with the textbook searches and heuristics side by side.
- Rust developers who need to solve small and medium PDDL tasks (puzzles, logistics, robot task sequencing) in-process, without shelling out to an external planner.
- Researchers comparing forward, bidirectional and heuristic search on the same grounded task, with node counts and timings from `--stats`.
- If you only need to parse, check or write PDDL, use [`pddl-rs`](https://github.com/sunsided/pddl-rs) directly. For heuristic search over your own graph rather than a PDDL task, see [`heuristic-search`](https://github.com/sunsided/heuristic-search), and for width-based search without a heuristic, [`width-search`](https://github.com/sunsided/width-search).

Part of the [planning and search crates](https://planningandsearch.rs/); see also this crate's [overview page](https://planningandsearch.rs/crates/miniplan/).

## Features

- **PDDL 3.x parsing** via [pddl-rs](https://github.com/sunsided/pddl-rs)
- **Grounding** to a compact bitset-based internal representation
- **Planners**:
  - `bfs` — blind breadth-first search (fewest steps; ignores action costs)
  - `astar` — A* with pluggable heuristics (optimal with `scp`, `lmcut`, `hmax` or `zero`; the default `hff` may miss the cheapest plan)
  - `gbfs` — greedy best-first search (fast, non-optimal)
  - `bidij` — bidirectional Dijkstra (cost-aware, optimal)
  - `symbolic` — symbolic bidirectional uniform-cost search on decision diagrams (optimal)
  - `decoupled` — A* with LM-cut that searches independent parts of a task separately, such as the packages of a transport task (optimal)
  - `portfolio` — runs `astar` with `scp`, `symbolic` and `decoupled` at the same time and returns the first answer (optimal; uses three cores and more memory)
  - `bibfs-uc` — bidirectional BFS (fewest steps; ignores action costs)
  - `nbs` — Near-Optimal Bidirectional Search (heuristic-guided, non-optimal with HFF)
  - `bae` — Bidirectional A* with Error / BAE* (heuristic-guided, non-optimal with HFF)
  - `pop` — partial-order causal-link planner (plan-space search, non-optimal); reports the ordering constraints the plan needs, not only a sequence. Rejects conditional effects
- **Lifted planners** (no grounding; STRIPS with typing, constants, negative preconditions, equality, disjunction and constant action costs; reject quantified preconditions, conditional effects, derived predicates and costs from numeric fluents):
  - `lifted-bfs` — breadth-first search (fewest steps)
  - `lifted-gbfs` — greedy best-first search with a lifted heuristic
  - `lifted-astar` — A* (optimal with `hmax` or `zero`)
  - `lifted-iw`, `lifted-siw` — iterated and serialized width (incomplete; exit code 4 when they give up)
  - `lifted-bfws` — best-first width search BFWS(f5)
- **Bidirectional heuristic search**: `bidij`, `bibfs-uc`, `nbs` (NBS), `bae` (BAE*)
- **Heuristics**: `hff` (relaxed-plan), `hadd`, `hmax`, `goal-count`, `blind` (admissible only if every action costs at least 1), `zero`, for grounded and lifted planners; `scp` (saturated cost partitioning over projections) and `lmcut` (landmark-cut), both admissible, for `astar`, `gbfs`, `nbs` and `bae` only
- **Optimality proofs**: `--proof` writes a proof that no plan is cheaper, or that there is none, for the independent checker VeriPB (see [Proofs](#proofs))
- **Output formats**: plain, IPC, JSON
- **Search limits**: time budget, node budget, memory limit
- **Structured logging** via `tracing`
- **Interactive terminal UI** (`miniplan tui`) for picking a problem, tuning the solver and viewing the plan

## Installation

### Library

```toml
[dependencies]
miniplan = "0.5"
```

### CLI

```bash
cargo install miniplan-cli --locked
```

The resulting binary is `miniplan` (not `miniplan-cli`).

Prebuilt binaries for Linux (glibc and static musl), macOS and Windows are attached to each
[GitHub Release](https://github.com/sunsided/miniplan/releases). Each one comes with a
CycloneDX SBOM and build attestations; verify a download with:

```bash
gh attestation verify <archive-or-binary> --repo sunsided/miniplan
```

### Build from source

```bash
git clone https://github.com/sunsided/miniplan
cd miniplan
cargo build --release
```

## Quick Start (CLI)

Solve a bundled example with search statistics:

```text
$ miniplan solve --stats examples/pddl/blocksworld.pddl
; cost = 8
; length = 8
(unstack(a,c))
(put-down(a))
(pick-up(c))
(stack(c,d))
(pick-up(b))
(stack(b,c))
(pick-up(a))
(stack(a,b))
Search stats:
  Nodes expanded: 27
  Nodes generated: 45
  Plan cost: 8.00
  Plan length: 8
  Time: 3.451169ms
```

Parse and ground a problem without solving:

```bash
miniplan check examples/pddl/gripper.pddl
```

List available planners and heuristics:

```text
$ miniplan list-planners
Available planners:
  astar        A* search with pluggable heuristic
  bae          Bidirectional A* with Error (BAE*, Sadhukhan 2013)
  bfs          Breadth-first search
  bibfs-uc     Bidirectional BFS (uniform-cost, not cost-aware)
  bidij        Bidirectional Dijkstra (cost-aware)
  decoupled    Decoupled A* search with the LM-cut heuristic
  gbfs         Greedy best-first search
  nbs          Near-Optimal Bidirectional Search (Chen et al. 2017)
  pop          Partial-order causal-link planner (plan-space search)
  portfolio    Parallel portfolio: A* with scp, symbolic and decoupled search
  symbolic     Symbolic bidirectional uniform-cost search (BDDs)

Available lifted planners (no grounding):
  lifted-astar Lifted A* search (no grounding)
  lifted-bfs   Lifted breadth-first search (no grounding)
  lifted-bfws  Lifted best-first width search BFWS(f5) (no grounding)
  lifted-gbfs  Lifted greedy best-first search (no grounding)
  lifted-iw    Lifted iterated width IW(k) (incomplete, no grounding)
  lifted-siw   Lifted serialized IW (incomplete, no grounding)

Available heuristics:
  blind
  goal-count
  hadd
  hmax
  hff
  lmcut
  scp
  zero
```

## CLI Reference

### Commands

| Command | Description |
|---------|-------------|
| `solve` | Solve a PDDL problem |
| `check` | Parse and ground a problem (no search) |
| `validate` | Check a plan file with an independent validator (`--plan`); exits with 0 if it is valid, 1 if not |
| `list-planners` | Show available planners and heuristics |
| `tui` | Interactive terminal UI: pick a domain and problem, tune the solver, run it and view the plan |

### `solve` Flags

| Flag | Default | Description |
|------|---------|-------------|
| `-p, --planner` | `astar` | Planner to use (`bfs`, `astar`, `gbfs`, `bidij`, `bibfs-uc`, `nbs`, `bae`, `symbolic`, `decoupled`, `portfolio`, `pop`, or a lifted planner: `lifted-bfs`, `lifted-gbfs`, `lifted-astar`, `lifted-iw`, `lifted-siw`, `lifted-bfws`) |
| `-H, --heuristic` | `hff` (h^FF) | Heuristic (`hff`, `hadd`, `hmax`, `goal-count`, `blind`, `zero`, or `scp` and `lmcut` for `astar`, `gbfs`, `nbs` and `bae`); unknown names are rejected. `pop` ranks open conditions instead: `hff` and `hadd` use h^add, `blind` and `zero` cost nothing |
| `-O, --option` | — | Planner option `KEY=VALUE`, repeatable: `heuristic` (same as `-H`, overrides it) or `width` (`1` or `2`, novelty width of `lifted-iw`, `lifted-siw`, `lifted-bfws`); other keys are rejected |
| `-t, --timeout` | — | Time budget for grounding and search together (e.g. `30s`, `2m`); `symbolic` can overrun this by seconds while it works on very large decision diagrams |
| `--max-nodes` | — | Maximum nodes to expand |
| `--max-memory` | — | Maximum resident memory of the process during grounding and search, in MiB (checked throughout grounding and every 256 expansions; setting up a heuristic is not covered; `symbolic` limits its decision diagrams instead) |
| `-o, --output` | `-` | Output file (`-` for stdout) |
| `--format` | `plain` | Output format: `plain` writes steps as `(move(a,b))`, `ipc` as `(move a b)` for plan validators, `json` an object; `pop` plans add `; order i < j` lines or a JSON `orderings` list |
| `--stats` | — | Print search statistics to stderr |
| `--validate` | — | Check the plan and its cost with an independent validator before writing it |
| `--proof` | — | Prove that the plan is optimal, or that there is none, and write the proof to `PATH.opb` and `PATH.pbp` (see [Proofs](#proofs)). `--timeout` and `--max-memory` apply to it separately; exits with 5 if there is no proof |
| `--domain` | — | Domain name (when input contains multiple) |
| `--problem` | — | Problem name (when input contains multiple) |
| `-v` | — | Verbosity (count-based: `-v` info, `-vv` debug, `-vvv` trace) |

### Exit Codes

| Code | Meaning |
|------|--------|
| 0 | Plan found |
| 1 | Provably unsolvable |
| 2 | Search limit reached (time, nodes or memory) |
| 3 | Unknown outcome |
| 4 | An incomplete search (`lifted-iw`, `lifted-siw`) gave up without a plan |
| 5 | Error: bad arguments, unreadable or invalid files, or an unsupported PDDL feature |

## Library Usage

```rust,no_run
use std::path::PathBuf;

use miniplan::pddl_io::load_files_named;
use miniplan::ground::ground;
use miniplan::search::{Solver, PlannerChoice, PlannerKind, PlannerConfig, SearchLimits, SearchOutcome};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Load PDDL files (one combined, or domain + problem)
    let files = [PathBuf::from("examples/pddl/blocksworld.pddl")];
    let (domain, problem) = load_files_named(&files, None, None)?;

    // Ground the task
    let task = ground(&domain, &problem)?;

    // Configure and run the solver
    let solver = Solver::new();

    let mut config = PlannerConfig::default();
    config.opts.insert("heuristic".to_owned(), "hff".to_owned());

    let choice = PlannerChoice {
        kind: PlannerKind::Astar,
        config,
    };

    let limits = SearchLimits::default();
    let outcome = solver.solve_task(&task, &choice, &limits)?;

    match outcome {
        SearchOutcome::Plan(plan, stats) => {
            println!("Plan found (cost={:.2}, length={}):", stats.plan_cost, stats.plan_length);
            println!("{}", plan);
        }
        SearchOutcome::Unsolvable(_) => {
            eprintln!("Problem is provably unsolvable.");
        }
        SearchOutcome::LimitReached(_) => {
            eprintln!("Search limit reached.");
        }
        // SearchOutcome is #[non_exhaustive].
        _ => eprintln!("Unknown search outcome."),
    }

    Ok(())
}
```

See [docs.rs](https://docs.rs/miniplan) for the full API.

## Supported PDDL Features

| Feature | Status |
|---------|--------|
| STRIPS | Supported |
| Typing | Supported |
| Negative preconditions | Supported |
| Conditional effects | Supported |
| Disjunctive preconditions | Supported (via DNF grounding) |
| `imply` and negated formulas | Supported; without quantifiers in the lifted planners |
| Quantified preconditions | Supported by the grounded planners |
| Derived predicates | Supported by the grounded planners, also recursive ones and with negation, but not through a cycle of negations |
| Derived predicates that actions can change | Supported by `bfs`, `astar`, `gbfs`, `decoupled` and `portfolio`; rejected by the other planners and by `--proof`. `scp` ignores conditions on them, so prefer `hmax` or `lmcut` if the goal needs one |
| Numeric fluents | Conditions, goals and all five assignment operators: supported by `bfs`, `astar`, `gbfs` and `portfolio`, rejected by the other planners and by `--proof`. Changes of a fluent that a condition reads are not supported inside `when`. Search may not end if values can grow without bound |
| `:metric` | `minimize` of any expression over numeric fluents and `(total-time)` that every action raises by a fixed amount, with up to 6 decimal places. The lifted planners need `(minimize (total-cost))` with whole costs |
| Durative actions | Rejected, not yet supported |
| Constraints, timed initial literals, `either` types | Rejected |

## Examples

Eighteen PDDL files are bundled in `examples/pddl/`:

| Problem | Domain | Recommended Planner |
|---------|--------|---------------------|
| `blocksworld.pddl` | Blocksworld | `astar` |
| `gripper-small.pddl` | Gripper (2 balls) | `bfs` |
| `gripper.pddl` | Gripper (4 balls) | `astar` |
| `logistics.pddl` | Logistics | `bfs` / `pop` |
| `air-cargo.pddl` | Air Cargo (problems `air-cargo-p1` to `-p3`) | `astar` / `gbfs` / `pop` |
| `ferry.pddl` | Ferry | `bfs` |
| `rovers-small.pddl` | Rovers | `bfs` / `pop` |
| `grid.pddl` | Grid with keys and locked doors (negative preconditions) | `astar` |
| `hanoi.pddl` | Towers of Hanoi | `astar` |
| `hanoi-derived.pddl` | Towers of Hanoi with a derived predicate | `astar` |
| `eight-puzzle.pddl` | Eight puzzle (problems `eight-puzzle-easy`, `eight-puzzle-scrambled`) | `astar` |
| `n-puzzle-small.pddl` | Eight puzzle, two moves from solved | `bfs` |
| `have-cake.pddl` | Have cake and eat it: unsolvable on purpose | any (exit code 1) |
| `zombies-survivors.pddl` | River crossing with numeric fluents | `astar` |
| `warehouse-small.pddl`, `warehouse.pddl`, `warehouse-large.pddl` | Warehouse robots and crates, 4×4 to 10×10 floor | `lifted-bfws` (see [Lifted planning](#lifted-planning)) |
| `logistics-large.pddl` | Logistics, 5 cities of 8 locations | `lifted-bfws` |

Run all examples via the Taskfile:

```bash
task example        # Full demo sweep
task example:blocksworld   # Single example
```

### Partial-order plans

`pop` returns only the orderings a plan needs. In Air Cargo P2 three planes each load, fly
and unload their own cargo, so the plan is three independent chains:

```text
$ miniplan solve -p pop --problem air-cargo-p2 examples/pddl/air-cargo.pddl
; cost = 9
; length = 9
(load(c3,p3,atl))
(fly(p3,atl,sfo))
(unload(c3,p3,sfo))
(load(c2,p2,jfk))
(fly(p2,jfk,sfo))
(unload(c2,p2,sfo))
(load(c1,p1,sfo))
(fly(p1,sfo,jfk))
(unload(c1,p1,jfk))
; order 0 < 1
; order 1 < 2
; order 3 < 4
; order 4 < 5
; order 6 < 7
; order 7 < 8
```

The steps are one valid sequence; any order that respects the `; order i < j` lines (0-based
step indices) works too, so the three chains can run in parallel. On `ferry.pddl` the single
ferry forces every step after the previous one. With `--format json` the same pairs come
as an `orderings` list of `[i, j]` arrays. `task example:pop`, `task example:pop:ferry`
and `task example:compare:pop` run these, and
`cargo run -p miniplan --example partial_order` groups the steps into parallel layers from
the library.

### Proofs

A plan is easy to check. That no cheaper plan exists is not, so with `--proof` miniplan writes
the reason down for [VeriPB](https://gitlab.com/MIAOresearch/software/VeriPB), a proof checker
that knows nothing about planning:

```bash
cargo install veripb   # needs Rust 1.92
miniplan solve -H scp --validate --proof gripper examples/pddl/gripper.pddl
python3 scripts/verify_proof.py gripper.opb gripper.pbp
```

`--validate` checks that the plan works and what it costs, and the proof shows that every plan
costs at least as much. The script checks the form of the claim and then runs `veripb`. What
remains to be trusted is the grounder and the description of the task at the top of the `.opb`
file.

- Any planner works, since the proof is made from the task and the cost alone. If the plan is not
  optimal, there is no proof.
- The claim counts only what the actions add to the metric, and with fractional costs in units of
  0.1, 0.01 and so on, whichever makes all costs whole. A plan of cost 2.5 whose metric starts at
  2 has the claim "at least 5".
- For a problem without a plan, the proof treats every action as free and shows that a plan
  would still cost at least 1.
- Making the proof takes up to about ten times as long as `astar` with `hmax`, and a hard problem
  gives files of hundreds of megabytes. A problem that only `scp` solves quickly can be out of
  reach.

### Lifted planning

Four larger problems compare the two approaches. The grounder makes one
operator for every typed binding of an action whose static preconditions hold, so their size
grows with the number of objects:

| Problem | Contents | Grounded operators |
|---------|----------|--------------------|
| `warehouse-small.pddl` | 4×4 floor, 2 robots, 3 crates | 288 |
| `warehouse.pddl` | 7×7 floor, 3 robots, 5 crates | 1 974 |
| `warehouse-large.pddl` | 10×10 floor, 4 robots, 10 crates | 9 440 |
| `logistics-large.pddl` | 5 cities of 8 locations, 5 trucks, 10 packages | 13 600 |

In the warehouse, robots drive between adjacent floor cells, never two in one cell, and
carry one crate at a time to the docks along the top row.

Wall-clock times of one release-build run on one machine, with a 60 s limit, including
grounding or lifting (plan length in brackets):

| Problem | `gbfs -H hadd` | `lifted-gbfs -H hadd` | `lifted-siw` | `lifted-bfws` |
|---------|----------------|-----------------------|--------------|---------------|
| `warehouse.pddl` | 0.05 s (52) | 6.6 s (115) | 0.4 s (48) | 0.2 s (51) |
| `warehouse-large.pddl` | 2.8 s (155) | limit | 4.7 s (99) | 3.1 s (122) |
| `logistics-large.pddl` | 0.6 s (30) | 40 s (30) | 42 s (35) | 4.0 s (54) |

Grounding takes less than 0.1 s on all of these, so the grounded search is the fastest here.
`lifted-siw` and `lifted-bfws` find shorter plans on `warehouse-large.pddl`. Lifted planning
is for tasks with too many objects to ground.
`task example:lifted`, `task example:compare:lifted` and `task example:lifted:large` run
these.

## Development

This project uses [Task](https://taskfile.dev/) for automation.

```bash
task --list-all        # List all available tasks
task verify            # fmt + check + lint + test (full gate)
task example           # Run the full example suite
```

A [pre-commit](https://pre-commit.com/) configuration is included (`.pre-commit-config.yaml`) for lint checks before commits.

## Benchmarks

`scripts/benchmark.py` measures coverage on the problem sets of past planning competitions. It
checks every plan with [`pddl-validate`](https://crates.io/crates/pddl-validate), which shares
no code with miniplan, and never counts an error as solved.

```bash
cargo build --release
git clone https://github.com/aibasel/downward-benchmarks
python3 scripts/benchmark.py downward-benchmarks --config gbfs:hff --config astar:hmax --per-domain 3
```

## Project Layout

```text
crates/miniplan/         Core library
  src/
    ground/              PDDL grounding
    heuristic/           Heuristic implementations (h^FF, h^add, h^max, …)
    lifted/              Lifted task, translation, successor generation, relaxed exploration
    pddl_io.rs           PDDL file loading
    plan.rs              Plan representation and formatting
    search/              Planner implementations (BFS, A*, GBFS, bidirectional searches, POP, lifted)
    task.rs              Grounded task representation
bins/miniplan-cli/       CLI binary (produces `miniplan`)
examples/pddl/           Bundled PDDL problems
Taskfile.dist.yaml       Task definitions
```

## Roadmap

- More PDDL coverage: durative actions and metrics that depend on the state

## MSRV

The minimum supported Rust version is **1.91** (`symbolic-search` and `decoupled-search`). It is a signal, not a contract:
it may rise in a minor release when a dependency or a language feature needs it, and the
changelog says so.

## Contributing

See [CONTRIBUTING.md](https://github.com/sunsided/miniplan/blob/main/CONTRIBUTING.md).

## License

Licensed under the **European Union Public Licence 1.2** (EUPL-1.2). See the [SPDX entry](https://spdx.org/licenses/EUPL-1.2.html) or the [official EU page](https://joinup.ec.europa.eu/collection/eupl) for details.

The Rust example programs in `crates/miniplan/examples/` are public domain (CC0-1.0), so you
can copy them into anything. Per-file licensing is declared in
[`REUSE.toml`](https://github.com/sunsided/miniplan/blob/main/REUSE.toml).

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion
in this work by you shall be licensed as above, without any additional terms or conditions.

## Acknowledgements

- [pddl-rs](https://github.com/sunsided/pddl-rs) — PDDL parser, forked and maintained for this project.
- Jörg Hoffmann & Bernhard Nebel — The FF planning system and relaxed-plan heuristic (Hoffmann & Nebel, *The FF Planning System: Fast Planning Generation*, JAIR 2001).
