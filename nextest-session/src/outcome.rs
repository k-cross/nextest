// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Mapping a finished run to an outcome.

use nextest_metadata::NextestExitCode;
use nextest_runner::{
    helpers::plural,
    reporter::events::{RunFailureStep, RunOutcome},
    run_mode::NextestRunMode,
};
use tracing::{info, warn};

/// How to treat a run in which no tests were selected.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NoTestsBehavior {
    /// Succeed.
    Pass,

    /// Succeed, with a warning.
    Warn,

    /// Fail.
    Fail,

    /// Fail, except on a rerun, where outstanding tests decide instead.
    Auto,
}

/// Why a run that executed did not succeed.
///
/// This is the shared truth about the outcome; each frontend maps it onto its
/// own error type or exit-code convention. [`exit_code`](Self::exit_code)
/// carries the canonical code so the mapping cannot drift between them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunFailure {
    /// No tests were selected to run.
    NoTestsRun {
        /// Whether the run was in test or benchmark mode.
        mode: NextestRunMode,

        /// Whether this outcome came from the default behavior rather than an
        /// explicit request to fail.
        is_default: bool,
    },

    /// A setup script failed.
    SetupScriptFailed,

    /// At least one test failed, or the run was cancelled after a failure.
    TestRunFailed,

    /// A rerun finished without seeing all of the outstanding tests.
    RerunTestsOutstanding {
        /// How many outstanding tests were not seen.
        count: usize,
    },
}

impl RunFailure {
    /// Returns the process exit code for this failure.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::NoTestsRun { .. } => NextestExitCode::NO_TESTS_RUN,
            Self::SetupScriptFailed => NextestExitCode::SETUP_SCRIPT_FAILED,
            Self::TestRunFailed => NextestExitCode::TEST_RUN_FAILED,
            Self::RerunTestsOutstanding { .. } => NextestExitCode::RERUN_TESTS_OUTSTANDING,
        }
    }
}

/// Determines the final outcome of a test run.
///
/// A `no_tests` of `None` behaves as [`NoTestsBehavior::Auto`] but is reported
/// as the default rather than a choice. `outstanding_not_seen_count` is `Some`
/// exactly when the run was a rerun.
pub fn final_outcome(
    mode: NextestRunMode,
    outcome: RunOutcome,
    no_tests: Option<NoTestsBehavior>,
    outstanding_not_seen_count: Option<usize>,
) -> Result<(), RunFailure> {
    match outcome {
        RunOutcome::NoTestsRun => match no_tests {
            Some(NoTestsBehavior::Pass) => return Ok(()),
            Some(NoTestsBehavior::Warn) => {
                warn!("no {} to run", plural::tests_plural(mode));
                return Ok(());
            }
            Some(NoTestsBehavior::Auto) | None if outstanding_not_seen_count.is_some() => {}
            Some(NoTestsBehavior::Auto | NoTestsBehavior::Fail) | None => {
                return Err(RunFailure::NoTestsRun {
                    mode,
                    is_default: no_tests.is_none(),
                });
            }
        },
        RunOutcome::Success => {}
        RunOutcome::Cancelled { step } | RunOutcome::Failed { step } => {
            return Err(match step {
                RunFailureStep::SetupScript => RunFailure::SetupScriptFailed,
                RunFailureStep::Test => RunFailure::TestRunFailed,
            });
        }
    }

    match outstanding_not_seen_count {
        Some(0) => {
            info!("no outstanding tests remain");
            Ok(())
        }
        Some(count) => Err(RunFailure::RerunTestsOutstanding { count }),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nextest_runner::reporter::events::{FinalRunStats, RunStatsFailureKind};

    #[test]
    fn final_outcome_matrix() {
        use FinalRunStats::{NoTestsRun, Success};
        use NoTestsBehavior::*;

        let none_run = |is_default| {
            Err(RunFailure::NoTestsRun {
                mode: NextestRunMode::Test,
                is_default,
            })
        };
        let outstanding = |count| Err(RunFailure::RerunTestsOutstanding { count });
        let test_failed = Err(RunFailure::TestRunFailed);
        let script_failed = Err(RunFailure::SetupScriptFailed);

        let script = RunStatsFailureKind::SetupScript;
        let test = RunStatsFailureKind::Test {
            initial_run_count: 5,
            not_run: 2,
        };
        let failed = |kind| FinalRunStats::Failed { kind };
        let cancelled = |kind| FinalRunStats::Cancelled { reason: None, kind };

        for (stats, no_tests, outstanding_count, expected) in [
            (NoTestsRun, Some(Pass), None, Ok(())),
            (NoTestsRun, Some(Warn), None, Ok(())),
            (NoTestsRun, Some(Fail), None, none_run(false)),
            (NoTestsRun, Some(Fail), Some(0), none_run(false)),
            (NoTestsRun, Some(Auto), None, none_run(false)),
            (NoTestsRun, Some(Auto), Some(5), outstanding(5)),
            (NoTestsRun, Some(Auto), Some(0), Ok(())),
            (NoTestsRun, None, None, none_run(true)),
            (NoTestsRun, None, Some(3), outstanding(3)),
            (Success, None, None, Ok(())),
            (Success, None, Some(0), Ok(())),
            (Success, None, Some(2), outstanding(2)),
            (failed(test), None, None, test_failed),
            (failed(test), None, Some(10), test_failed),
            (failed(test), Some(Pass), None, test_failed),
            (cancelled(test), None, None, test_failed),
            (failed(script), None, None, script_failed),
            (cancelled(script), None, None, script_failed),
        ] {
            let outcome = RunOutcome::from_final_stats(stats);
            assert_eq!(
                final_outcome(NextestRunMode::Test, outcome, no_tests, outstanding_count),
                expected,
                "{stats:?} with no-tests {no_tests:?} and outstanding {outstanding_count:?}"
            );
        }
    }
}
