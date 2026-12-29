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
    let is_rerun = outstanding_not_seen_count.is_some();

    match outcome {
        RunOutcome::NoTestsRun => match no_tests {
            Some(NoTestsBehavior::Pass) => return Ok(()),
            Some(NoTestsBehavior::Warn) => {
                warn!("no {} to run", plural::tests_plural(mode));
                return Ok(());
            }
            Some(NoTestsBehavior::Fail) => {
                return Err(RunFailure::NoTestsRun {
                    mode,
                    is_default: false,
                });
            }
            Some(NoTestsBehavior::Auto) => {
                if !is_rerun {
                    return Err(RunFailure::NoTestsRun {
                        mode,
                        is_default: false,
                    });
                }
            }
            None => {
                if !is_rerun {
                    return Err(RunFailure::NoTestsRun {
                        mode,
                        is_default: true,
                    });
                }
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
    use nextest_runner::reporter::events::{FinalRunStats, RunStats, RunStatsFailureKind};

    fn make_single_run(
        initial_run_count: usize,
        finished_count: usize,
        passed: usize,
        failed: usize,
    ) -> RunOutcome {
        RunOutcome::from_final_stats(
            RunStats {
                initial_run_count,
                finished_count,
                passed,
                failed,
                ..Default::default()
            }
            .summarize_final(),
        )
    }

    #[test]
    fn final_outcome_matrix() {
        struct Case {
            description: &'static str,
            outcome: RunOutcome,
            no_tests: Option<NoTestsBehavior>,
            outstanding: Option<usize>,
            expected: Result<(), RunFailure>,
        }

        let no_tests_run = make_single_run(0, 0, 0, 0);
        let all_passed = make_single_run(5, 5, 5, 0);
        let some_failed = make_single_run(5, 5, 3, 2);

        let cases = [
            Case {
                description: "no-tests=pass succeeds",
                outcome: no_tests_run,
                no_tests: Some(NoTestsBehavior::Pass),
                outstanding: None,
                expected: Ok(()),
            },
            Case {
                description: "no-tests=warn succeeds",
                outcome: no_tests_run,
                no_tests: Some(NoTestsBehavior::Warn),
                outstanding: None,
                expected: Ok(()),
            },
            Case {
                description: "no-tests=fail fails",
                outcome: no_tests_run,
                no_tests: Some(NoTestsBehavior::Fail),
                outstanding: None,
                expected: Err(RunFailure::NoTestsRun {
                    mode: NextestRunMode::Test,
                    is_default: false,
                }),
            },
            Case {
                description: "no-tests=auto fails outside a rerun",
                outcome: no_tests_run,
                no_tests: Some(NoTestsBehavior::Auto),
                outstanding: None,
                expected: Err(RunFailure::NoTestsRun {
                    mode: NextestRunMode::Test,
                    is_default: false,
                }),
            },
            Case {
                description: "no-tests=auto reports outstanding tests on a rerun",
                outcome: no_tests_run,
                no_tests: Some(NoTestsBehavior::Auto),
                outstanding: Some(5),
                expected: Err(RunFailure::RerunTestsOutstanding { count: 5 }),
            },
            Case {
                description: "no-tests=auto succeeds on a rerun with no outstanding tests",
                outcome: no_tests_run,
                no_tests: Some(NoTestsBehavior::Auto),
                outstanding: Some(0),
                expected: Ok(()),
            },
            Case {
                description: "default fails outside a rerun with is_default: true",
                outcome: no_tests_run,
                no_tests: None,
                outstanding: None,
                expected: Err(RunFailure::NoTestsRun {
                    mode: NextestRunMode::Test,
                    is_default: true,
                }),
            },
            Case {
                description: "default reports outstanding tests on a rerun",
                outcome: no_tests_run,
                no_tests: None,
                outstanding: Some(3),
                expected: Err(RunFailure::RerunTestsOutstanding { count: 3 }),
            },
            Case {
                description: "a passing run succeeds",
                outcome: all_passed,
                no_tests: None,
                outstanding: None,
                expected: Ok(()),
            },
            Case {
                description: "a passing rerun with no outstanding tests succeeds",
                outcome: all_passed,
                no_tests: None,
                outstanding: Some(0),
                expected: Ok(()),
            },
            Case {
                description: "a passing rerun with outstanding tests fails",
                outcome: all_passed,
                no_tests: None,
                outstanding: Some(2),
                expected: Err(RunFailure::RerunTestsOutstanding { count: 2 }),
            },
            Case {
                description: "test failures fail the run",
                outcome: some_failed,
                no_tests: None,
                outstanding: None,
                expected: Err(RunFailure::TestRunFailed),
            },
            Case {
                description: "test failures take precedence over outstanding tests",
                outcome: some_failed,
                no_tests: None,
                outstanding: Some(10),
                expected: Err(RunFailure::TestRunFailed),
            },
        ];

        for case in cases {
            assert_eq!(
                final_outcome(
                    NextestRunMode::Test,
                    case.outcome,
                    case.no_tests,
                    case.outstanding,
                ),
                case.expected,
                "{}",
                case.description
            );
        }
    }

    #[test]
    fn setup_script_failures_are_distinct_from_test_failures() {
        for final_stats in [
            FinalRunStats::Failed {
                kind: RunStatsFailureKind::SetupScript,
            },
            FinalRunStats::Cancelled {
                reason: None,
                kind: RunStatsFailureKind::SetupScript,
            },
        ] {
            let outcome = RunOutcome::from_final_stats(final_stats);
            assert_eq!(
                final_outcome(NextestRunMode::Test, outcome, None, None),
                Err(RunFailure::SetupScriptFailed),
                "{final_stats:?} is a setup script failure"
            );
        }

        for final_stats in [
            FinalRunStats::Failed {
                kind: RunStatsFailureKind::Test {
                    initial_run_count: 5,
                    not_run: 0,
                },
            },
            FinalRunStats::Cancelled {
                reason: None,
                kind: RunStatsFailureKind::Test {
                    initial_run_count: 5,
                    not_run: 2,
                },
            },
        ] {
            let outcome = RunOutcome::from_final_stats(final_stats);
            assert_eq!(
                final_outcome(NextestRunMode::Test, outcome, None, None),
                Err(RunFailure::TestRunFailed),
                "{final_stats:?} is a test failure"
            );
        }

        assert_eq!(
            final_outcome(
                NextestRunMode::Test,
                RunOutcome::Failed {
                    step: RunFailureStep::Test,
                },
                Some(NoTestsBehavior::Pass),
                None,
            ),
            Err(RunFailure::TestRunFailed),
            "--no-tests=pass doesn't mask a failed run"
        );
    }

    #[test]
    fn exit_codes_match_the_canonical_constants() {
        assert_eq!(
            RunFailure::NoTestsRun {
                mode: NextestRunMode::Test,
                is_default: true,
            }
            .exit_code(),
            NextestExitCode::NO_TESTS_RUN,
        );
        assert_eq!(
            RunFailure::SetupScriptFailed.exit_code(),
            NextestExitCode::SETUP_SCRIPT_FAILED,
        );
        assert_eq!(
            RunFailure::TestRunFailed.exit_code(),
            NextestExitCode::TEST_RUN_FAILED,
        );
        assert_eq!(
            RunFailure::RerunTestsOutstanding { count: 1 }.exit_code(),
            NextestExitCode::RERUN_TESTS_OUTSTANDING,
        );
    }
}
