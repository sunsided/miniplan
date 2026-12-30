//! Command-line front end for the miniplan PDDL planner.
//!
//! Parses the arguments with clap, then dispatches to one subcommand: `solve` runs a planner
//! and writes the plan, `check` only parses and grounds, `validate` checks a plan file,
//! `list-planners` prints the registry, and `tui` starts the interactive terminal UI.
//!
//! `solve` exits with code 0 when a plan was found, 1 when the problem is unsolvable, 2 when
//! a search limit was hit, 3 for an unknown outcome and 4 when an incomplete search (such as
//! `lifted-iw`) gave up without a plan. `validate` exits with 0 for a valid plan and 1 for an
//! invalid one. Every subcommand exits with [`EXIT_ERROR`] on an
//! error, such as an unreadable file or an unknown flag.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::{self, ExitCode};
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};

use miniplan::ground::ground;
use miniplan::pddl_io::{Domain, Problem, load_files_named};
use miniplan::plan::Plan;
use miniplan::search::{
    PlannerChoice, PlannerConfig, PlannerKind, SearchLimits, SearchOutcome, SearchStats, Solver,
};

mod duration;
mod plan_writer;
mod proof;
mod tui;
mod validate;

use plan_writer::{OutputFormat, write_plan};

/// Exit code of every failure that is not the outcome of a search. Differs from the outcome
/// codes, so a script cannot mistake a wrong path for an unsolvable problem.
const EXIT_ERROR: u8 = 5;

/// Top-level command-line arguments.
#[derive(Parser)]
#[command(name = "miniplan", about = "A small PDDL planner", version)]
struct Cli {
    /// The subcommand to run.
    #[command(subcommand)]
    command: Command,

    /// Verbosity level (-v info, -vv debug, -vvv trace)
    #[arg(short, long, global = true, action = clap::ArgAction::Count)]
    verbose: u8,
}

/// The subcommands of the CLI.
#[derive(Subcommand)]
enum Command {
    /// Solve a PDDL problem
    Solve(SolveArgs),
    /// Parse and ground a PDDL problem (no search)
    Check {
        /// Input PDDL file(s)
        #[arg(required = true)]
        input: Vec<PathBuf>,

        /// Domain name to select (when input contains multiple domains)
        #[arg(long)]
        domain: Option<String>,

        /// Problem name to select (when input contains multiple problems)
        #[arg(long)]
        problem: Option<String>,
    },
    /// Check a plan file against a PDDL problem with an independent validator
    Validate {
        /// Input PDDL file(s) — one combined, or domain + problem
        #[arg(required = true)]
        input: Vec<PathBuf>,

        /// Plan file, one `(name arg1 arg2)` per line, as `solve --format ipc` writes it
        #[arg(long)]
        plan: PathBuf,

        /// Domain name to select (when input contains multiple domains)
        #[arg(long)]
        domain: Option<String>,

        /// Problem name to select (when input contains multiple problems)
        #[arg(long)]
        problem: Option<String>,
    },
    /// List available planners and heuristics
    ListPlanners,
    /// Launch the interactive TUI
    Tui {
        /// Input PDDL file(s) — any mix of domains and problems
        #[arg(required = true)]
        input: Vec<PathBuf>,
    },
}

/// Arguments of the `solve` subcommand.
#[derive(Args)]
struct SolveArgs {
    /// Input PDDL file(s) — one combined, or domain + problem
    #[arg(required = true)]
    input: Vec<PathBuf>,

    /// Domain name to select (when input contains multiple domains)
    #[arg(long)]
    domain: Option<String>,

    /// Problem name to select (when input contains multiple problems)
    #[arg(long)]
    problem: Option<String>,

    /// Planner to use
    #[arg(short = 'p', long, default_value = "astar")]
    planner: String,

    /// Heuristic to use (ignored for blind planners)
    #[arg(short = 'H', long, default_value = "hff")]
    heuristic: String,

    /// Timeout duration (e.g. "30s", "2m")
    #[arg(short = 't', long, value_parser = duration::parse_duration)]
    timeout: Option<Duration>,

    /// Maximum number of nodes to expand
    #[arg(long)]
    max_nodes: Option<u64>,

    /// Planner option as KEY=VALUE (repeatable): `heuristic` (as -H, overrides it) or
    /// `width` (1 or 2, for lifted-iw, lifted-siw and lifted-bfws)
    #[arg(short = 'O', long = "option", value_name = "KEY=VALUE")]
    options: Vec<String>,

    /// Maximum resident memory of the process during grounding and search, in MiB
    #[arg(long, value_name = "MIB")]
    max_memory: Option<u64>,

    /// Output file for the plan ("-" for stdout)
    #[arg(short = 'o', long, default_value = "-")]
    output: String,

    /// Output format
    #[arg(long, default_value = "plain")]
    format: OutputFormat,

    /// Print search statistics to stderr
    #[arg(long)]
    stats: bool,

    /// Check the plan and its cost with an independent validator before writing it
    #[arg(long)]
    validate: bool,

    /// Prove that the plan is optimal, or that there is none, and write the proof for the
    /// `VeriPB` checker to PATH.opb and PATH.pbp. The limits apply to it separately
    #[arg(long, value_name = "PATH")]
    proof: Option<PathBuf>,
}

/// Parses the command line, sets up logging and runs the chosen subcommand.
///
/// Prints any error to stderr and exits with [`EXIT_ERROR`]. `--help` and `--version` arrive
/// as clap errors, too, but succeed.
fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => {
            let _ = error.print();
            return if error.use_stderr() {
                ExitCode::from(EXIT_ERROR)
            } else {
                ExitCode::SUCCESS
            };
        }
    };
    init_tracing(cli.verbose);

    match run(cli.command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Error: {error:?}");
            ExitCode::from(EXIT_ERROR)
        }
    }
}

/// Runs one subcommand.
///
/// # Errors
///
/// Returns the error of the subcommand: loading, grounding, planner selection, search or
/// writing the plan failed.
fn run(command: Command) -> Result<()> {
    match command {
        Command::Solve(args) => cmd_solve(&args),
        Command::Check {
            input,
            domain,
            problem,
        } => cmd_check(&input, domain.as_deref(), problem.as_deref()),
        Command::Validate {
            input,
            plan,
            domain,
            problem,
        } => cmd_validate(&input, &plan, domain.as_deref(), problem.as_deref()),
        Command::ListPlanners => {
            cmd_list_planners();
            Ok(())
        }
        Command::Tui { input } => tui::run(&input),
    }
}

/// Installs a tracing subscriber for the `miniplan` target at the level `verbose` asks for.
///
/// `0` installs nothing, `1` logs at info, `2` at debug and anything higher at trace.
fn init_tracing(verbose: u8) {
    let filter = match verbose {
        0 => return,
        1 => "miniplan=info",
        2 => "miniplan=debug",
        _ => "miniplan=trace",
    };

    // Logs go to stderr so they never mix with the plan on stdout.
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .init();
}

/// Runs the `solve` subcommand: load, ground or lift, search, then report the outcome.
///
/// Never returns on a completed search: the process exits with the code of the outcome
/// (see the crate docs).
///
/// # Errors
///
/// Returns an error when the files cannot be loaded, the task cannot be grounded or lifted, the
/// planner name is unknown, the search fails or the plan cannot be written.
fn cmd_solve(args: &SolveArgs) -> Result<()> {
    let solver = Solver::new();

    let (domain, problem) =
        load_files_named(&args.input, args.domain.as_deref(), args.problem.as_deref())
            .context("Failed to load PDDL files")?;
    tracing::info!(
        "Loaded domain '{}' and problem '{}'",
        domain.name().to_string(),
        problem.name().to_string()
    );

    let limits = SearchLimits {
        time_budget: args.timeout,
        node_budget: args.max_nodes,
        memory_mb: args.max_memory,
    };
    let choice = planner_choice(&args.planner, &args.heuristic, &args.options)?;

    let outcome = solver
        .solve_pddl(&domain, &problem, &choice, &limits)
        .context("Failed to ground, lift or search the task")?;

    report_outcome(outcome, args, &limits, (&domain, &problem))
}

/// The planner options `-O` accepts. The built-in planner factories read exactly these:
/// `heuristic` (`heuristic_option` and the `pop` factory in `miniplan::search`, and the
/// lifted `heuristic_option`) and `width` (the lifted `width_option`).
const PLANNER_OPTIONS: [&str; 2] = ["heuristic", "width"];

/// Builds the planner selection for `planner_name`, passing `heuristic_name` along and
/// then every `KEY=VALUE` of `options`, so `-O heuristic=...` overrides `-H`.
///
/// # Errors
///
/// Returns an error when `planner_name` is not a known [`PlannerKind`], or an option has no
/// `=` or a key outside [`PLANNER_OPTIONS`].
fn planner_choice(
    planner_name: &str,
    heuristic_name: &str,
    options: &[String],
) -> Result<PlannerChoice> {
    let kind: PlannerKind = planner_name.parse().map_err(|e| anyhow::anyhow!("{e}"))?;

    let mut config = PlannerConfig::default();
    config
        .opts
        .insert("heuristic".to_owned(), heuristic_name.to_owned());

    for option in options {
        let (key, value) = parse_option(option)?;
        config.opts.insert(key.to_owned(), value.to_owned());
    }

    Ok(PlannerChoice { kind, config })
}

/// Splits one `-O` argument into its key and value.
///
/// # Errors
///
/// Returns an error when `option` has no `=` or its key is not in [`PLANNER_OPTIONS`].
fn parse_option(option: &str) -> Result<(&str, &str)> {
    let Some((key, value)) = option.split_once('=') else {
        anyhow::bail!("invalid planner option `{option}`: expected KEY=VALUE");
    };

    if !PLANNER_OPTIONS.contains(&key) {
        anyhow::bail!(
            "unknown planner option `{key}` (expected one of: {})",
            PLANNER_OPTIONS.join(", ")
        );
    }

    Ok((key, value))
}

/// Writes the plan or a failure message, prints statistics if asked, and exits the process.
///
/// Exit codes: 0 plan found, 1 unsolvable, 2 limit reached, 3 unknown outcome, 4 an
/// incomplete search found no plan.
///
/// # Errors
///
/// Returns an error only when a found plan cannot be written or fails `--validate`, or when
/// `--proof` fails; otherwise it never returns.
fn report_outcome(
    outcome: SearchOutcome,
    args: &SolveArgs,
    limits: &SearchLimits,
    (domain, problem): (&Domain, &Problem),
) -> Result<()> {
    let prove = |plan: Option<&Plan>| match &args.proof {
        Some(path) => proof::write_proof(domain, problem, plan, limits, path),
        None => Ok(()),
    };

    match outcome {
        SearchOutcome::Plan(plan, stats) => {
            if args.validate {
                validate::check_found_plan(domain, problem, &plan)?;
            }

            write_plan(&plan, &args.format, &args.output)?;
            if args.stats {
                print_full_stats(&stats);
            }

            prove(Some(&plan))?;
            process::exit(0);
        }
        SearchOutcome::Unsolvable(stats) => {
            eprintln!("Problem is unsolvable.");
            if args.stats {
                print_short_stats(&stats);
            }

            prove(None)?;
            process::exit(1);
        }
        SearchOutcome::LimitReached(stats) => {
            eprintln!("Search limit reached.");
            if args.stats {
                print_short_stats(&stats);
            }

            process::exit(2);
        }
        SearchOutcome::NoPlanFound(stats) => {
            eprintln!("No plan found (incomplete search gave up).");
            if args.stats {
                print_short_stats(&stats);
            }

            process::exit(4);
        }
        _ => {
            eprintln!("Unknown search outcome.");
            process::exit(3);
        }
    }
}

/// Prints all statistics of a successful search to stderr.
fn print_full_stats(stats: &SearchStats) {
    eprintln!("Search stats:");
    eprintln!("  Nodes expanded: {}", stats.nodes_expanded);
    eprintln!("  Nodes generated: {}", stats.nodes_generated);
    eprintln!("  Plan cost: {:.2}", stats.plan_cost);
    eprintln!("  Plan length: {}", stats.plan_length);
    eprintln!("  Time: {:?}", stats.elapsed);
}

/// Prints the expansion count and elapsed time of a search that found no plan to stderr.
fn print_short_stats(stats: &SearchStats) {
    eprintln!("Search stats:");
    eprintln!("  Nodes expanded: {}", stats.nodes_expanded);
    eprintln!("  Time: {:?}", stats.elapsed);
}

/// Runs the `check` subcommand: load and ground the task, then print its size.
///
/// # Errors
///
/// Returns an error when the files cannot be loaded or the task cannot be grounded.
fn cmd_check(
    inputs: &[PathBuf],
    domain_name: Option<&str>,
    problem_name: Option<&str>,
) -> Result<()> {
    let (domain, problem) =
        load_files_named(inputs, domain_name, problem_name).context("Failed to load PDDL files")?;
    tracing::info!(
        "Loaded domain '{}' and problem '{}'",
        domain.name().to_string(),
        problem.name().to_string()
    );

    let task = ground(&domain, &problem).context("Failed to ground task")?;
    println!("Task grounded successfully:");
    println!("  Facts: {}", task.num_facts());
    println!("  Operators: {}", task.operators.len());
    println!("  Objects: {}", task.objects.len());
    println!("  Domain: {}", task.metadata.domain_name);
    println!("  Problem: {}", task.metadata.problem_name);

    Ok(())
}

/// Runs the `validate` subcommand: loads the task, checks the plan file and prints the verdict.
///
/// Exits the process with code 1 when the plan is invalid.
///
/// # Errors
///
/// Returns an error when the files cannot be loaded or the plan cannot be judged.
fn cmd_validate(
    inputs: &[PathBuf],
    plan: &Path,
    domain_name: Option<&str>,
    problem_name: Option<&str>,
) -> Result<()> {
    let (domain, problem) =
        load_files_named(inputs, domain_name, problem_name).context("Failed to load PDDL files")?;
    if !validate::validate_file(&domain, &problem, plan)? {
        process::exit(1);
    }

    Ok(())
}

/// Runs the `list-planners` subcommand: prints every registered planner and heuristic.
fn cmd_list_planners() {
    let solver = Solver::new();

    println!("Available planners:");
    for p in solver.registry.planners() {
        println!("  {:<12} {}", p.name, p.description);
    }

    println!();
    println!("Available lifted planners (no grounding):");
    for p in solver.registry.lifted_planners() {
        println!("  {:<12} {}", p.name, p.description);
    }

    println!();
    println!("Available heuristics:");
    for h in solver.registry.heuristics() {
        println!("  {h}");
    }
}
