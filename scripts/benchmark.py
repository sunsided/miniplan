#!/usr/bin/env python3
"""Measure planner coverage on a directory of competition benchmarks.

    cargo build --release
    git clone https://github.com/aibasel/downward-benchmarks
    python3 scripts/benchmark.py downward-benchmarks --config astar:hmax --config gbfs:hff

Expects one directory per domain, with `domain.pddl` for all problems, or a domain file per
problem (`p01-domain.pddl`, `domain_p01.pddl`). Every plan is checked by miniplan's independent
validator (`solve --validate`).

Prints two scores per domain and configuration: coverage (solved problems, that is, a valid plan
or a proof that none exists) and the agile score of the planning competition (1 for a solution
within a second, falling logarithmically to 0 at the time limit). `--output` keeps the raw runs
as JSON lines. Errors, among them unsupported PDDL, are counted separately and never as solved.

Times are wall-clock, so leave cores free: `--jobs` defaults to a quarter of them.
"""

import argparse
import json
import math
import os
import re
import resource
import subprocess
import sys
import time
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

OUTCOMES = {0: "plan", 1: "unsolvable", 2: "limit", 4: "gave up"}
SOLVED = ("plan", "unsolvable")
GRACE_SECONDS = 5


def is_domain(path):
    return "domain" in path.name


def domain_for(problem):
    """The domain file of `problem`, or None."""
    stem = problem.stem
    candidates = [f"{stem}-domain.pddl", f"domain_{stem}.pddl", f"domain-{stem}.pddl"]
    prefix = re.match(r"p\d+", stem)
    if prefix:
        candidates += [f"{prefix[0]}-domain.pddl", f"domain_{prefix[0]}.pddl"]

    for name in [*candidates, "domain.pddl"]:
        if (path := problem.with_name(name)).exists():
            return path
    return None


def find_tasks(root, domains, per_domain):
    """All (domain name, domain file, problem file), at most `per_domain` per domain."""
    tasks = []
    for directory in sorted(path for path in root.iterdir() if path.is_dir()):
        if domains and directory.name not in domains:
            continue

        problems = sorted(p for p in directory.glob("*.pddl") if not is_domain(p))
        pairs = [(directory.name, domain_for(p), p) for p in problems]
        tasks += [pair for pair in pairs if pair[1]][:per_domain]
    return tasks


def run(args, config, task):
    """Runs one configuration on one task."""
    name, domain, problem = task
    planner, _, heuristic = config.partition(":")
    command = [args.binary, "solve", domain, problem, "-p", planner, "--validate", "--stats"]
    command += ["-t", f"{args.time}s", "-o", os.devnull]
    if heuristic:
        command += ["-H", heuristic]

    def limit_memory():
        size = args.memory * 1024 * 1024
        resource.setrlimit(resource.RLIMIT_AS, (size, size))
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))

    start = time.monotonic()
    try:
        done = subprocess.run(
            command, capture_output=True, text=True, timeout=args.time + GRACE_SECONDS,
            preexec_fn=limit_memory, check=False,
        )
        code, log = done.returncode, done.stderr
    except subprocess.TimeoutExpired:
        code, log = 2, ""
    seconds = time.monotonic() - start

    # A negative code is a signal: the allocator aborts at the memory limit.
    outcome = "memory" if code < 0 else OUTCOMES.get(code, "error")
    cost = re.search(r"Plan cost: ([\d.]+)", log)
    return {
        "config": config, "domain": name, "problem": problem.name, "outcome": outcome,
        "seconds": round(seconds, 3), "cost": float(cost[1]) if cost else None,
        "error": log.strip()[-300:] if outcome == "error" else None,
    }


def agile_score(result, limit):
    if result["outcome"] not in SOLVED or result["seconds"] >= limit:
        return 0.0
    return 1.0 if result["seconds"] <= 1 else 1 - math.log(result["seconds"]) / math.log(limit)


def print_table(results, configs, limit):
    cells = defaultdict(lambda: [0, 0.0])
    tasks = defaultdict(set)
    for result in results:
        for row in (result["domain"], "TOTAL"):
            cell = cells[row, result["config"]]
            cell[0] += result["outcome"] in SOLVED
            cell[1] += agile_score(result, limit)
            tasks[row].add((result["domain"], result["problem"]))

    rows = sorted(name for name in tasks if name != "TOTAL") + ["TOTAL"]
    width = max(map(len, rows))
    print(f"{'coverage / agile':<{width}} {'tasks':>6} " + " ".join(f"{c:>18}" for c in configs))
    for row in rows:
        scores = (f"{cells[row, c][0]:>9} / {cells[row, c][1]:>6.1f}" for c in configs)
        print(f"{row:<{width}} {len(tasks[row]):>6} " + " ".join(scores))

    print()
    for config in configs:
        counts = defaultdict(int)
        for result in results:
            counts[result["outcome"]] += result["config"] == config
        print(f"{config}: " + ", ".join(f"{n} {o}" for o, n in sorted(counts.items()) if n))


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("root", type=Path, help="directory with one subdirectory per domain")
    parser.add_argument("--config", action="append", metavar="PLANNER[:HEURISTIC]", required=True)
    parser.add_argument("--domain", action="append", help="only this domain (repeatable)")
    parser.add_argument("--per-domain", type=int, help="only the first N problems per domain")
    parser.add_argument("--time", type=int, default=30, help="seconds per run (default 30)")
    parser.add_argument("--memory", type=int, default=4096, help="MiB per run (default 4096)")
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 1) // 4))
    parser.add_argument("--output", type=Path, help="write every run as a JSON line")
    parser.add_argument("--binary", default="target/release/miniplan")
    args = parser.parse_args()
    if args.time < 2:
        parser.error("--time must be at least 2 seconds")

    tasks = find_tasks(args.root, args.domain, args.per_domain)
    if not tasks:
        sys.exit(f"no benchmark tasks found in {args.root}")

    with ThreadPoolExecutor(args.jobs) as pool:
        work = [(config, task) for task in tasks for config in args.config]
        results = list(pool.map(lambda item: run(args, *item), work))

    if args.output:
        args.output.write_text("".join(json.dumps(result) + "\n" for result in results))
    print_table(results, args.config, args.time)


if __name__ == "__main__":
    main()
