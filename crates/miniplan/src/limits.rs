//! Time and memory limits for the work before a search: grounding and lifting.

use std::cell::Cell;
use std::time::Instant;

use crate::error::MiniplanError;
use crate::search::SearchLimits;

/// Calls of [`SetupLimits::check`] between two looks at the memory, since reading the memory
/// of the process costs a system call.
const MEMORY_CHECK_INTERVAL: u32 = 256;

/// Bytes per mebibyte, the unit of [`SearchLimits::memory_mb`].
const MIB: u64 = 1024 * 1024;

/// Whether the process uses more than `max_mib` mebibytes of resident memory.
///
/// Never `true` on platforms where the memory of the process cannot be read.
pub(crate) fn over_memory(max_mib: u64) -> bool {
    memory_stats::memory_stats().is_some_and(|memory| exceeds_mib(memory.physical_mem, max_mib))
}

/// Whether `bytes` of resident memory exceed a limit of `max_mib` mebibytes.
///
/// `bytes` is a `usize`, which is at most 64 bits wide on every supported target, so the
/// conversion cannot fail; the `u64::MAX` fallback only exists for wider `usize`s.
fn exceeds_mib(bytes: usize, max_mib: u64) -> bool {
    u64::try_from(bytes).unwrap_or(u64::MAX) > max_mib.saturating_mul(MIB)
}

/// When grounding or lifting must stop. The default has no limits.
#[derive(Default)]
pub(crate) struct SetupLimits {
    /// The time at which to stop.
    deadline: Option<Instant>,
    /// The most resident memory of the process, in mebibytes.
    memory_mb: Option<u64>,
    /// The number of calls of [`SetupLimits::check`] so far, wrapping around.
    checks: Cell<u32>,
}

impl SetupLimits {
    /// The time and memory part of `limits`, for work that began at `start`.
    pub(crate) fn new(limits: &SearchLimits, start: Instant) -> Self {
        Self {
            deadline: limits.time_budget.and_then(|time| start.checked_add(time)),
            memory_mb: limits.memory_mb,
            checks: Cell::new(0),
        }
    }

    /// Fails once a limit is used up. Reads the memory on the first call and then on every
    /// [`MEMORY_CHECK_INTERVAL`]th.
    ///
    /// # Errors
    ///
    /// Returns [`MiniplanError::SearchLimit`] past the deadline or above the memory limit.
    pub(crate) fn check(&self) -> Result<(), MiniplanError> {
        let used_up = |what: &str| {
            let message = format!("{what} budget used up before the search started");
            Err(MiniplanError::SearchLimit(message))
        };

        if self.deadline.is_some_and(|end| Instant::now() >= end) {
            return used_up("time");
        }

        let checks = self.checks.get();
        self.checks.set(checks.wrapping_add(1));
        if checks.is_multiple_of(MEMORY_CHECK_INTERVAL) && self.memory_mb.is_some_and(over_memory) {
            return used_up("memory");
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ground::ground_until;
    use crate::lifted::lift_until;
    use crate::pddl_io::load_combined_str;

    /// The limit is in MiB: 4 MiB of memory is within a 4 MiB limit, one byte more is over,
    /// and a KiB or GiB reading of the unit would land on the wrong side of these.
    #[test]
    fn memory_limit_is_in_mebibytes() {
        let four_mib = 4 * 1024 * 1024;

        assert!(!exceeds_mib(four_mib, 4));
        assert!(exceeds_mib(four_mib + 1, 4));
        assert!(!exceeds_mib(four_mib, 5));
        assert!(exceeds_mib(1, 0));
        assert!(!exceeds_mib(usize::MAX, u64::MAX));
    }

    /// Grounding and lifting stop once the memory limit is reached. Any process uses more
    /// than 0 MiB.
    #[test]
    fn grounding_and_lifting_stop_at_the_memory_limit() {
        let (domain, problem) = load_combined_str(
            "(define (domain d) (:predicates (at ?x))
               (:action go :parameters (?x ?y) :precondition (at ?x) :effect (at ?y)))
             (define (problem p) (:domain d) (:objects a b) (:init (at a))
               (:goal (forall (?x) (at ?x))))",
        )
        .expect("source parses");
        let limits = |memory_mb| {
            let limits = SearchLimits {
                memory_mb,
                ..SearchLimits::default()
            };
            SetupLimits::new(&limits, Instant::now())
        };

        assert!(ground_until(&domain, &problem, &limits(Some(1 << 40))).is_ok());
        assert!(lift_until(&domain, &problem, &limits(Some(1 << 40))).is_ok());
        for error in [
            ground_until(&domain, &problem, &limits(Some(0))).err(),
            lift_until(&domain, &problem, &limits(Some(0))).err(),
        ] {
            assert!(
                matches!(error, Some(MiniplanError::SearchLimit(_))),
                "{error:?}"
            );
        }
    }
}
