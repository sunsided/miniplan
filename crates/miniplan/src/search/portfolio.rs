//! A portfolio of optimal planners ([`Portfolio`]) that run at the same time.

use std::panic::resume_unwind;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::{Duration, Instant};

use crate::error::MiniplanError;
use crate::heuristic::HScp;
use crate::search::outcome::{Budget, Cancel};
use crate::search::{
    Astar, Decoupled, Planner, SearchLimits, SearchOutcome, SearchStats, Symbolic,
};
use crate::task::Task;

/// Runs one planner until it is done, reaches a limit or is cancelled.
type Run = fn(&Task, &SearchLimits, &Cancel) -> Result<SearchOutcome, MiniplanError>;

/// The planners of the portfolio. All are optimal, so the first answer is final.
const PLANNERS: [Run; 3] = [
    |task, limits, cancel| Ok(Astar::new(Box::new(HScp)).solve_until(task, limits, cancel)),
    symbolic,
    Decoupled::solve_until,
];

/// Runs [`Symbolic`] with a third of the memory limit.
///
/// The other two planners measure the memory of the whole process, but the limit of
/// [`Symbolic`] only covers its own decision diagrams.
///
/// # Errors
///
/// Returns the errors of [`Symbolic`].
fn symbolic(
    task: &Task,
    limits: &SearchLimits,
    cancel: &Cancel,
) -> Result<SearchOutcome, MiniplanError> {
    let limits = SearchLimits {
        memory_mb: limits.memory_mb.map(|mib| mib / 3),
        ..limits.clone()
    };

    Symbolic::solve_until(task, &limits, cancel)
}

/// Three optimal planners at the same time, each on its own thread: A* with
/// [`HScp`], which is admissible, [`Symbolic`] and [`Decoupled`].
///
/// Returns the first plan or proof that there is none. Which planner is strong depends on the
/// task, so together they solve more tasks than each alone, but use three cores and more
/// memory. All three always run, even if fewer cores are free. Plans are optimal; which of
/// several cheapest plans is returned can differ between runs.
///
/// # Limits
///
/// The time budget is exact: the portfolio returns once it is used up. The planners that are
/// still running then, or when another planner has answered, are told to stop. They do so in
/// the background, possibly seconds later. [`SearchLimits::node_budget`] applies to each
/// planner, which counts its own expansions: of states, of sets of states ([`Symbolic`]) or of
/// decoupled states ([`Decoupled`]). All planners share [`SearchLimits::memory_mb`].
/// [`SearchStats`] counts the work of the planner that answered.
///
/// # Examples
///
/// ```
/// use miniplan::search::{Planner, Portfolio};
///
/// assert_eq!(Portfolio.name(), "portfolio");
/// ```
pub struct Portfolio;

impl Planner for Portfolio {
    fn name(&self) -> &'static str {
        "portfolio"
    }

    fn describe(&self) -> &'static str {
        "Parallel portfolio: A* with scp, symbolic and decoupled search"
    }

    /// Runs the planners on `task`.
    ///
    /// # Errors
    ///
    /// Returns the error of a planner if every planner rejects the task.
    fn solve(
        &mut self,
        task: &Task,
        limits: &SearchLimits,
    ) -> Result<SearchOutcome, MiniplanError> {
        race(&PLANNERS, task, limits)
    }
}

/// Cancels the planners of a [`race`] when it ends, however it ends.
struct CancelOnDrop(Cancel);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// Runs `planners` at the same time and returns the first plan or proof that there is none.
///
/// The threads are not scoped: a scope would wait for the slowest planner to stop.
///
/// # Errors
///
/// Returns the error of a planner if every planner fails.
///
/// # Panics
///
/// Panics if a planner panics and no other planner answers.
fn race(
    planners: &[Run],
    task: &Task,
    limits: &SearchLimits,
) -> Result<SearchOutcome, MiniplanError> {
    let start = Instant::now();
    let budget = Budget::start(limits);
    let cancel = CancelOnDrop(Cancel::default());
    let shared = Arc::new(task.clone());
    let (sender, results) = channel();
    let threads: Vec<_> = planners
        .iter()
        .map(|&run| {
            let (task, limits) = (Arc::clone(&shared), limits.clone());
            let (cancel, sender) = (Arc::clone(&cancel.0), sender.clone());
            thread::spawn(move || {
                // Nobody listens any more once the race is over.
                let _ = sender.send(run(&task, &limits, &cancel));
            })
        })
        .collect();
    drop(sender);

    let mut errors = Vec::new();
    loop {
        let rest = limits
            .time_budget
            .map_or(Duration::MAX, |time| time.saturating_sub(start.elapsed()));
        match results.recv_timeout(rest) {
            Ok(Ok(SearchOutcome::LimitReached(_))) => {}
            Ok(Ok(answer)) => return Ok(answer),
            Ok(Err(error)) => errors.push(error),
            Err(RecvTimeoutError::Timeout) => {
                return Ok(budget.limit_reached(SearchStats::default()));
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }

    for thread in threads {
        thread.join().unwrap_or_else(|panic| resume_unwind(panic));
    }

    match errors.pop() {
        Some(error) if errors.len() + 1 == planners.len() => Err(error),
        _ => Ok(budget.limit_reached(SearchStats::default())),
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::heuristic::HZero;
    use crate::random_task::random_task;
    use crate::search::test_support::{
        check_against_blind_search, check_limits, make_op, make_test_task,
    };

    /// A planner that finds the empty plan.
    const ANSWERS: Run =
        |task, limits, cancel| Ok(Astar::new(Box::new(HZero)).solve_until(task, limits, cancel));

    /// A planner that reaches a limit.
    const GIVES_UP: Run = |_, _, _| Ok(SearchOutcome::LimitReached(SearchStats::default()));

    /// A planner that rejects the task.
    const FAILS: Run = |_, _, _| Err(MiniplanError::Unsupported("test".to_owned()));

    /// A planner that only ends when it is cancelled.
    const HANGS: Run = |_, _, cancel| {
        while !cancel.load(Ordering::Relaxed) {
            thread::sleep(Duration::from_millis(1));
        }
        Ok(SearchOutcome::LimitReached(SearchStats::default()))
    };

    /// Races `planners` on a task whose goal already holds.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`race`].
    fn race_on_solved(
        planners: &[Run],
        time_budget: Option<Duration>,
    ) -> Result<SearchOutcome, MiniplanError> {
        let task = make_test_task(1, &[0], &[0], &[], Vec::new());
        let limits = SearchLimits {
            time_budget,
            ..SearchLimits::default()
        };

        race(planners, &task, &limits)
    }

    /// One answer is enough, whatever the other planners do.
    #[test]
    fn first_answer_wins() {
        for others in [[HANGS, HANGS], [FAILS, GIVES_UP]] {
            let outcome = race_on_solved(&[others[0], ANSWERS, others[1]], None);
            assert!(
                matches!(outcome, Ok(SearchOutcome::Plan(..))),
                "{outcome:?}"
            );
        }
    }

    /// The time limit holds even if a planner ignores it.
    #[test]
    fn returns_at_the_time_limit() {
        let outcome = race_on_solved(&[HANGS], Some(Duration::from_millis(20)));
        assert!(
            matches!(outcome, Ok(SearchOutcome::LimitReached(_))),
            "{outcome:?}"
        );
    }

    /// An error only counts if no planner accepts the task.
    #[test]
    fn fails_only_if_all_planners_fail() {
        let outcome = race_on_solved(&[FAILS, GIVES_UP], None);
        assert!(
            matches!(outcome, Ok(SearchOutcome::LimitReached(_))),
            "{outcome:?}"
        );
        assert!(race_on_solved(&[FAILS, FAILS], None).is_err());
    }

    /// A panic is passed on, not reported as a limit.
    #[test]
    #[should_panic(expected = "planner bug")]
    fn passes_on_a_panic() {
        let _ = race_on_solved(&[GIVES_UP, |_, _, _| panic!("planner bug")], None);
    }

    /// Every planner of the portfolio stops when it is cancelled.
    #[test]
    fn planners_stop_when_cancelled() {
        let ops = vec![make_op(0, "go", &[0], &[], &[1], &[0], 1)];
        let task = make_test_task(10, &[0], &[1], &[], ops);
        let limits = SearchLimits::default();
        for (index, run) in PLANNERS.iter().enumerate() {
            let cancelled = Cancel::new(true.into());
            let outcome = run(&task, &limits, &cancelled);
            assert!(
                matches!(outcome, Ok(SearchOutcome::LimitReached(_))),
                "planner {index}: {outcome:?}"
            );
            let outcome = run(&task, &limits, &Cancel::default());
            assert!(
                matches!(outcome, Ok(SearchOutcome::Plan(..))),
                "planner {index}: {outcome:?}"
            );
        }
    }

    /// A used-up budget of any kind ends the search without an answer.
    #[test]
    fn stops_at_every_limit() {
        check_limits(&mut Portfolio);
    }

    proptest! {
        /// Finds a plan of the same cost as blind A*, or agrees that there is none.
        #[test]
        fn agrees_with_blind_search(task in random_task()) {
            check_against_blind_search(&mut Portfolio, &task);
        }
    }
}
