//! End-to-end tests of the `miniplan` binary's non-interactive subcommands.

use std::process::Command;

/// `--help` succeeds and lists the main subcommands.
#[test]
fn test_cli_help() {
    let output = Command::new(env!("CARGO_BIN_EXE_miniplan"))
        .arg("--help")
        .output()
        .expect("CLI should run");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("solve"));
    assert!(stdout.contains("check"));
    assert!(stdout.contains("list-planners"));
}

/// `list-planners` succeeds and lists the core planners.
#[test]
fn test_cli_list_planners() {
    let output = Command::new(env!("CARGO_BIN_EXE_miniplan"))
        .arg("list-planners")
        .output()
        .expect("CLI should run");

    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("astar"));
    assert!(stdout.contains("bfs"));
    assert!(stdout.contains("gbfs"));
}

/// `check` on a file with several problems fails without `--problem` and names every candidate.
#[test]
fn test_cli_check_multi_problem_errors() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let pddl_path = format!("{manifest_dir}/../../examples/pddl/air-cargo.pddl");

    let output = Command::new(env!("CARGO_BIN_EXE_miniplan"))
        .arg("check")
        .arg(&pddl_path)
        .output()
        .expect("CLI should run");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("test_cli_check_multi_problem_errors stderr: {stderr}");
    eprintln!("test_cli_check_multi_problem_errors stdout: {stdout}");
    eprintln!(
        "test_cli_check_multi_problem_errors exit: {:?}",
        output.status
    );

    assert!(!output.status.success(), "should fail without --problem");
    assert!(stderr.contains("air-cargo-p1"), "stderr should list p1");
    assert!(stderr.contains("air-cargo-p2"), "stderr should list p2");
    assert!(stderr.contains("air-cargo-p3"), "stderr should list p3");
}

/// `check --problem` picks one problem out of a multi-problem file and prints its size.
#[test]
fn test_cli_check_with_problem_flag() {
    let manifest_dir = env!("CARGO_MANIFEST_DIR");
    let pddl_path = format!("{manifest_dir}/../../examples/pddl/air-cargo.pddl");

    let output = Command::new(env!("CARGO_BIN_EXE_miniplan"))
        .arg("check")
        .arg(&pddl_path)
        .arg("--problem")
        .arg("air-cargo-p1")
        .output()
        .expect("CLI should run");

    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    eprintln!("test_cli_check_with_problem_flag stderr: {stderr}");
    eprintln!("test_cli_check_with_problem_flag stdout: {stdout}");
    eprintln!("test_cli_check_with_problem_flag exit: {:?}", output.status);

    assert!(output.status.success(), "should succeed with --problem");
    assert!(stdout.contains("Facts:"), "stdout should contain Facts");
    assert!(
        stdout.contains("Operators:"),
        "stdout should contain Operators"
    );
}

/// The plain plan `solve` prints for `gripper-small.pddl` with the default A* planner.
const GRIPPER_PLAIN_PLAN: &str = "; cost = 7\n; length = 7\n\
    (pick(ball1,rooma,left))\n(move(rooma,roomb))\n(drop(ball1,roomb,left))\n\
    (move(roomb,rooma))\n(pick(ball2,rooma,left))\n(move(rooma,roomb))\n\
    (drop(ball2,roomb,left))\n";

/// [`GRIPPER_PLAIN_PLAN`] in the IPC format.
const GRIPPER_IPC_PLAN: &str = "; cost = 7\n; length = 7\n\
    (pick ball1 rooma left)\n(move rooma roomb)\n(drop ball1 roomb left)\n\
    (move roomb rooma)\n(pick ball2 rooma left)\n(move rooma roomb)\n\
    (drop ball2 roomb left)\n";

/// A domain and problem in one file whose goal no action can reach.
const UNSOLVABLE_PDDL: &str = r"
(define (domain stuck)
  (:requirements :strips)
  (:predicates (ready) (done))
  (:action finish
    :parameters ()
    :precondition (ready)
    :effect (done)))
(define (problem stuck-1)
  (:domain stuck)
  (:init)
  (:goal (done)))
";

/// Path of `name` inside the repository's `examples/pddl` directory.
fn example(name: &str) -> String {
    format!("{}/../../examples/pddl/{name}", env!("CARGO_MANIFEST_DIR"))
}

/// A path in the system temp directory unique to this process and `tag`.
fn temp_path(tag: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("miniplan-cli-test-{}-{tag}", std::process::id()))
}

/// Runs the `miniplan` binary with `args` and returns its output.
fn run(args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_miniplan"))
        .args(args)
        .output()
        .expect("CLI should run")
}

/// Stdout of `output` as text.
fn stdout(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Stderr of `output` as text.
fn stderr(output: &std::process::Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// `solve` prints the plain plan to stdout by default and exits 0.
#[test]
fn solve_prints_plain_plan() {
    let output = run(&["solve", &example("gripper-small.pddl")]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), GRIPPER_PLAIN_PLAN);
}

/// `--format ipc` separates the arguments of each step by spaces.
#[test]
fn solve_ipc_format() {
    let output = run(&["solve", &example("gripper-small.pddl"), "--format", "ipc"]);

    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), GRIPPER_IPC_PLAN);
}

/// `--format json` prints a JSON object with cost, length and steps.
#[test]
fn solve_json_format() {
    let output = run(&["solve", &example("gripper-small.pddl"), "--format", "json"]);

    assert_eq!(output.status.code(), Some(0));
    let json: serde_json::Value = serde_json::from_str(&stdout(&output)).expect("valid JSON");
    assert_eq!(json["cost"], 7.0);
    assert_eq!(json["length"], 7);
    assert_eq!(json["steps"][0], "pick(ball1,rooma,left)");
    assert_eq!(json["steps"].as_array().map(Vec::len), Some(7));
}

/// An unknown `--format` is a usage error (exit code 5) that lists the valid formats.
#[test]
fn solve_rejects_unknown_format() {
    let output = run(&["solve", &example("gripper-small.pddl"), "--format", "bogus"]);

    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains("[possible values: plain, ipc, json]"));
}

/// `--output` writes the plan to a file and leaves stdout empty.
#[test]
fn solve_writes_output_file() {
    let path = temp_path("solve-output.plan");
    let output = run(&[
        "solve",
        &example("gripper-small.pddl"),
        "--output",
        path.to_str().unwrap(),
    ]);

    let written = std::fs::read_to_string(&path).expect("plan file written");
    let _ = std::fs::remove_file(&path);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
    assert_eq!(written, GRIPPER_PLAIN_PLAN);
}

/// An `--output` path in a missing directory fails with a write error.
#[test]
fn solve_reports_unwritable_output() {
    let path = temp_path("missing-dir").join("plan.txt");
    let output = run(&[
        "solve",
        &example("gripper-small.pddl"),
        "-o",
        path.to_str().unwrap(),
    ]);

    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains("Failed to write plan file"));
}

/// `--stats` adds the full search statistics to stderr after a plan was found.
#[test]
fn solve_prints_full_stats() {
    let output = run(&["solve", &example("gripper-small.pddl"), "--stats"]);

    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(0));
    for line in [
        "Search stats:",
        "Nodes expanded: ",
        "Nodes generated: ",
        "Plan cost: 7.00",
        "Plan length: 7",
    ] {
        assert!(stderr.contains(line), "missing {line:?} in {stderr}");
    }
}

/// A one-node budget stops the search: exit code 2 and short statistics.
#[test]
fn solve_limit_reached_exits_2() {
    let output = run(&[
        "solve",
        &example("gripper.pddl"),
        "--max-nodes",
        "1",
        "--stats",
    ]);

    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr.contains("Search limit reached."), "{stderr}");
    assert!(stderr.contains("Nodes expanded: 1"), "{stderr}");
    assert!(!stderr.contains("Nodes generated"), "{stderr}");
}

/// A problem whose goal is unreachable exits with code 1 and says it is unsolvable.
#[test]
fn solve_unsolvable_exits_1() {
    let path = temp_path("unsolvable.pddl");
    std::fs::write(&path, UNSOLVABLE_PDDL).unwrap();

    let output = run(&[
        "solve",
        path.to_str().unwrap(),
        "-p",
        "bfs",
        "-t",
        "10s",
        "--stats",
    ]);

    let _ = std::fs::remove_file(&path);
    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr.contains("Problem is unsolvable."), "{stderr}");
    assert!(stderr.contains("Search stats:"), "{stderr}");
}

/// `--proof` writes the claim with the cost of the plan and the derivation. For a problem
/// without a plan, the claim has free operators and the bound 1.
#[test]
fn solve_writes_a_proof() {
    let unsolvable = temp_path("unsolvable-proof.pddl");
    std::fs::write(&unsolvable, UNSOLVABLE_PDDL).unwrap();
    let gripper = example("gripper-small.pddl");
    let cases = [
        (gripper.as_str(), 0, "at least 7."),
        (unsolvable.to_str().unwrap(), 1, "at least 1."),
    ];

    for (problem, code, bound) in cases {
        let path = temp_path("proof");
        let output = run(&[
            "solve",
            problem,
            "-H",
            "hmax",
            "--proof",
            path.to_str().unwrap(),
        ]);
        assert_eq!(output.status.code(), Some(code), "{}", stderr(&output));

        let [formula, derivation] = [".opb", ".pbp"].map(|suffix| {
            let file = format!("{}{suffix}", path.display());
            let text = std::fs::read_to_string(&file).unwrap();
            std::fs::remove_file(file).unwrap();

            text
        });
        let claim = formula.lines().next().unwrap();
        assert!(claim.ends_with(bound), "{claim}");
        assert!(derivation.contains("conclusion UNSAT"));
    }

    std::fs::remove_file(unsolvable).unwrap();
}

/// A plan that is not optimal has no proof: exit code 5, but the plan is still written.
#[test]
fn solve_without_optimal_plan_writes_no_proof() {
    let problem = temp_path("detour.pddl");
    std::fs::write(
        &problem,
        "(define (domain d) (:requirements :strips :action-costs)
           (:predicates (a) (b) (c)) (:functions (total-cost) - number)
           (:action direct :parameters () :precondition (a)
             :effect (and (c) (increase (total-cost) 9)))
           (:action first :parameters () :precondition (a)
             :effect (and (b) (increase (total-cost) 1)))
           (:action second :parameters () :precondition (b)
             :effect (and (c) (increase (total-cost) 1))))
         (define (problem p) (:domain d) (:init (a) (= (total-cost) 0)) (:goal (c))
           (:metric minimize (total-cost)))",
    )
    .unwrap();
    let path = temp_path("no-proof");

    let output = run(&[
        "solve",
        problem.to_str().unwrap(),
        "-p",
        "bfs",
        "--proof",
        path.to_str().unwrap(),
    ]);

    std::fs::remove_file(problem).unwrap();
    assert_eq!(output.status.code(), Some(5));
    assert!(stdout(&output).contains("direct"), "{}", stdout(&output));
    assert!(
        stderr(&output).contains("a cheaper plan exists"),
        "{}",
        stderr(&output)
    );
    assert!(!path.with_extension("opb").exists());
}

/// Stdout and stderr of `output` together, for log lines whose stream is not part of the
/// contract.
fn all_output(output: &std::process::Output) -> String {
    stdout(output) + &stderr(output)
}

/// `--domain` and `--problem` select one problem of a multi-problem file.
#[test]
fn solve_selects_problem() {
    let output = run(&[
        "solve",
        &example("air-cargo.pddl"),
        "--domain",
        "air-cargo",
        "--problem",
        "air-cargo-p1",
    ]);

    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).starts_with("; cost = 6\n; length = 6\n"));
}

/// Every `-v` level logs what was loaded; without `-v` nothing is logged.
#[test]
fn verbosity_levels_log_loading() {
    let log_line = "Loaded domain 'gripper' and problem 'gripper-2'";
    let file = example("gripper-small.pddl");

    for flag in ["-v", "-vv", "-vvv"] {
        let output = run(&["solve", &file, flag]);

        assert_eq!(output.status.code(), Some(0), "{flag}");
        assert!(stderr(&output).contains(log_line), "{flag}");
        assert!(
            !stdout(&output).contains(log_line),
            "{flag}: logs on stdout"
        );
    }

    // Logs on stderr keep machine-readable stdout intact.
    let json = run(&["solve", &file, "-vv", "--format", "json"]);
    assert_eq!(json.status.code(), Some(0));
    serde_json::from_slice::<serde_json::Value>(&json.stdout).expect("stdout is valid JSON");

    let quiet = run(&["check", &file]);
    assert!(!all_output(&quiet).contains(log_line));
    let verbose = run(&["check", &file, "-v"]);
    assert!(all_output(&verbose).contains(log_line));
}

/// An unknown planner name fails and lists the valid planners.
#[test]
fn solve_rejects_unknown_planner() {
    let output = run(&["solve", &example("gripper-small.pddl"), "-p", "nope"]);

    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr.contains("unknown planner: nope"), "{stderr}");
    assert!(stderr.contains("astar"), "{stderr}");
}

/// An unknown heuristic name fails instead of silently falling back to hFF.
#[test]
fn solve_rejects_unknown_heuristic() {
    let output = run(&["solve", &example("gripper-small.pddl"), "-H", "nope"]);

    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr.contains("invalid heuristic name: nope"), "{stderr}");
}

/// A missing input file fails to load.
#[test]
fn solve_reports_unreadable_file() {
    let output = run(&["solve", "/nonexistent/miniplan/input.pddl"]);

    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains("Failed to load PDDL files"));
}

/// A usage error does not share the exit code of a search limit, and `--help` succeeds.
#[test]
fn usage_errors_exit_5() {
    assert_eq!(run(&["solve", "--bogus"]).status.code(), Some(5));
    assert_eq!(run(&["solve", "--help"]).status.code(), Some(0));
}

/// The time budget covers grounding: 40^5 bindings cannot be grounded in 200 ms.
#[test]
fn solve_timeout_covers_grounding() {
    let objects: Vec<String> = (0..40).map(|i| format!("o{i}")).collect();
    let objects = objects.join(" ");
    let path = temp_path("wide.pddl");
    std::fs::write(
        &path,
        format!(
            "(define (domain d) (:requirements :strips) (:predicates (p ?x) (done))
               (:action go :parameters (?a ?b ?c ?d ?e) :precondition ()
                 :effect (and (done) (p ?a))))
             (define (problem q) (:domain d) (:objects {objects}) (:init) (:goal (done)))"
        ),
    )
    .unwrap();

    let output = run(&["solve", path.to_str().unwrap(), "-t", "200ms"]);

    let _ = std::fs::remove_file(&path);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("Search limit reached."));
}

/// `check` grounds a single-problem file and prints the task size and names.
#[test]
fn check_prints_task_summary() {
    let output = run(&["check", &example("gripper-small.pddl")]);

    let stdout = stdout(&output);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        stdout.starts_with("Task grounded successfully:\n"),
        "{stdout}"
    );
    assert!(stdout.contains("  Objects: 5\n"), "{stdout}");
    assert!(stdout.contains("  Domain: gripper\n"), "{stdout}");
    assert!(stdout.contains("  Problem: gripper-2\n"), "{stdout}");
}

/// `check` with an unknown `--problem` fails and names the available problems.
#[test]
fn check_rejects_unknown_problem() {
    let output = run(&["check", &example("air-cargo.pddl"), "--problem", "nope"]);

    let stderr = stderr(&output);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr.contains("problem 'nope' not found"), "{stderr}");
    assert!(stderr.contains("air-cargo-p2"), "{stderr}");
}

/// `list-planners` lists planners with descriptions and the registered heuristics.
#[test]
fn list_planners_lists_heuristics() {
    let output = run(&["list-planners"]);

    let stdout = stdout(&output);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout.starts_with("Available planners:\n"), "{stdout}");
    assert!(stdout.contains("\nAvailable heuristics:\n"), "{stdout}");
    assert!(stdout.contains("  bibfs-uc"), "{stdout}");
}

/// A lifted planner solves without grounding and prints the plan in the grounder's format.
#[test]
fn solve_with_lifted_planner_prints_plan() {
    let output = run(&[
        "solve",
        &example("gripper-small.pddl"),
        "-p",
        "lifted-astar",
        "-H",
        "hmax",
    ]);

    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let stdout = stdout(&output);
    assert!(stdout.starts_with("; cost = 7\n; length = 7\n"), "{stdout}");
    assert!(stdout.contains("(pick("), "{stdout}");
}

/// An incomplete lifted search that gives up exits with code 4, not as unsolvable.
#[test]
fn solve_incomplete_search_gives_up_exits_4() {
    let output = run(&["solve", &example("gripper.pddl"), "-p", "lifted-iw"]);

    assert_eq!(output.status.code(), Some(4));
    assert!(
        stderr(&output).contains("No plan found (incomplete search gave up)."),
        "{}",
        stderr(&output)
    );
}

/// `list-planners` lists the lifted planners in their own section.
#[test]
fn list_planners_lists_lifted_planners() {
    let stdout = stdout(&run(&["list-planners"]));

    assert!(
        stdout.contains("Available lifted planners (no grounding):"),
        "{stdout}"
    );
    for name in [
        "lifted-bfs",
        "lifted-gbfs",
        "lifted-astar",
        "lifted-iw",
        "lifted-siw",
        "lifted-bfws",
    ] {
        assert!(stdout.contains(name), "{stdout} lacks {name}");
    }
}

/// `--max-memory` below what any process uses stops the search with exit code 2.
#[test]
fn solve_memory_limit_exits_2() {
    let output = run(&["solve", &example("gripper.pddl"), "--max-memory", "1"]);

    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    assert!(stderr(&output).contains("Search limit reached."));
}

/// `-O width=2` reaches the lifted width planners: IW(1) gives up on the Towers of Hanoi
/// (exit 4), IW(2) solves it.
#[test]
fn solve_option_sets_novelty_width() {
    let hanoi = example("hanoi.pddl");
    let width1 = run(&["solve", &hanoi, "-p", "lifted-iw"]);
    let width2 = run(&["solve", &hanoi, "-p", "lifted-iw", "-O", "width=2"]);

    assert_eq!(width1.status.code(), Some(4), "{}", stderr(&width1));
    assert_eq!(width2.status.code(), Some(0), "{}", stderr(&width2));
    assert!(
        stdout(&width2).starts_with("; cost = "),
        "{}",
        stdout(&width2)
    );
}

/// `-O heuristic=...` overrides `-H`, so an invalid heuristic given there is rejected.
#[test]
fn solve_option_overrides_heuristic_flag() {
    let output = run(&[
        "solve",
        &example("gripper-small.pddl"),
        "-H",
        "hff",
        "-O",
        "heuristic=no-such",
    ]);

    assert_ne!(output.status.code(), Some(0));
    assert!(stderr(&output).contains("no-such"), "{}", stderr(&output));
}

/// Malformed and unknown `-O` options fail and name what is accepted.
#[test]
fn solve_rejects_bad_options() {
    let gripper = example("gripper-small.pddl");
    let malformed = run(&["solve", &gripper, "-O", "width"]);
    let unknown = run(&["solve", &gripper, "-O", "depth=2"]);

    assert_ne!(malformed.status.code(), Some(0));
    assert!(
        stderr(&malformed).contains("expected KEY=VALUE"),
        "{}",
        stderr(&malformed)
    );
    assert_ne!(unknown.status.code(), Some(0));
    assert!(
        stderr(&unknown)
            .contains("unknown planner option `depth` (expected one of: heuristic, width)"),
        "{}",
        stderr(&unknown)
    );
}

/// A plan from `solve --validate --format ipc` passes `validate`; without its last step it
/// fails with exit code 1 and the unmet goal.
#[test]
fn validate_accepts_own_plan_and_rejects_a_cut_one() {
    let example = example("gripper-small.pddl");
    let plan_path = temp_path("validate.plan").display().to_string();
    let solved = run(&[
        "solve",
        &example,
        "--validate",
        "--format",
        "ipc",
        "--output",
        &plan_path,
    ]);
    assert_eq!(solved.status.code(), Some(0), "{}", stderr(&solved));

    let valid = run(&["validate", &example, "--plan", &plan_path]);
    assert_eq!(valid.status.code(), Some(0), "{}", stderr(&valid));
    assert!(stdout(&valid).starts_with("Plan is valid."));

    let plan = std::fs::read_to_string(&plan_path).expect("plan was written");
    let (cut, _) = plan
        .trim_end()
        .rsplit_once('\n')
        .expect("plan has several lines");
    std::fs::write(&plan_path, cut).expect("temp file is writable");

    let invalid = run(&["validate", &example, "--plan", &plan_path]);
    assert_eq!(invalid.status.code(), Some(1), "{}", stderr(&invalid));
    assert!(stdout(&invalid).contains("goal is not satisfied"));
}
