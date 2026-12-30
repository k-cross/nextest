// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The JSON Buck2's Starlark callbacks read.
//!
//! Buck2's callbacks are pure Starlark: they cannot run anything, so all the
//! judgement has to be here and the callback reduced to `json.decode`.
//!
//! Buck2 appends a listing entry's `filter` as the final argument of the run
//! command, so the two are one contract: a `filter` here must be something
//! the run mode can select, and the `name` reported for a result must be
//! the `name` the listing gave, or Buck2 cannot match them up.

use crate::errors::{ExpectedError, Result};
use nextest_session::{
    ChildSingleOutput, LiveSpec, MismatchReason, TestCaseName,
    events::{
        ChildExecutionOutputDescription, ChildOutputDescription, ExecuteStatus,
        ExecutionDescription, ExecutionResultDescription, ExecutionStatuses,
    },
    plural,
};
use serde::Serialize;
use std::{
    io::{self, Write},
    time::Duration,
};
use swrite::{SWrite, swrite, swriteln};

/// One entry in the listing Buck2 reads.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct ListedTest {
    /// What Buck2 displays for this test.
    pub(crate) name: String,

    /// What selects this test for execution: an
    /// [`UnfilteredTestCase`](nextest_session::UnfilteredTestCase), as JSON, so
    /// that running the test doesn't need to list the binary again.
    pub(crate) filter: String,

    /// The outcome Buck2 reports without running the test, if it has one.
    /// Older versions of Buck2 ignore this, and run the test instead.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) status: Option<BuckTestStatus>,

    /// Why that is the outcome.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,
}

/// A test's outcome, in Buck2's vocabulary.
///
/// `OMITTED` is deliberately absent: it means a test Buck2 chose not to run,
/// which is a decision made before this binary is invoked at all.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum BuckTestStatus {
    /// The test passed.
    Pass,

    /// The test failed.
    Fail,

    /// The test was not run.
    Skip,

    /// The test was terminated for running too long.
    Timeout,
}

/// One result in the report Buck2 reads.
#[derive(Clone, Debug, Serialize)]
pub(crate) struct TestResult {
    /// The name this test was listed under.
    pub(crate) name: String,

    /// How it went.
    pub(crate) status: BuckTestStatus,

    /// A one-line summary, shown against the result.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) message: Option<String>,

    /// How long the test took, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) duration: Option<f64>,

    /// The full diagnostic output.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) details: Option<String>,
}

/// Returns the name a test is listed and reported under.
///
/// The target label is included because Buck2 shows results from every target
/// together, and the same test path can appear under more than one of them --
/// a per-module target and an all-in-one target compiling the same sources,
/// say. The `filter` carries the bare test path, since that is what the binary
/// itself understands.
pub(crate) fn display_name(label: &str, test_name: &TestCaseName) -> String {
    format!("{label} - {test_name}")
}

/// Builds the result for a test that ran to completion.
pub(crate) fn result_from_finished(
    name: String,
    run_statuses: &ExecutionStatuses<LiveSpec>,
) -> TestResult {
    let duration = run_statuses
        .iter()
        .map(|status| status.time_taken)
        .sum::<Duration>()
        .as_secs_f64();

    let (status, message, details) = match run_statuses.describe() {
        ExecutionDescription::Success { single_status } => {
            (BuckTestStatus::Pass, tolerated_message(single_status), None)
        }
        ExecutionDescription::Flaky {
            last_status,
            prior_statuses,
            result,
        } => {
            let attempt = last_status.retry_data.attempt;
            let total_attempts = last_status.retry_data.total_attempts;
            let (status, message) = match result.fail_message(attempt, total_attempts) {
                Some(message) => (BuckTestStatus::Fail, message),
                None => {
                    let failed = prior_statuses.len();
                    (
                        BuckTestStatus::Pass,
                        format!(
                            "flaky: passed on attempt {attempt} of {total_attempts}, \
                             after {failed} failed {}",
                            plural::attempts_str(failed),
                        ),
                    )
                }
            };
            let details = prior_statuses.last().and_then(details_for);
            (status, Some(message), details)
        }
        ExecutionDescription::Failure { last_status, .. } => {
            let status = match &last_status.result {
                ExecutionResultDescription::Timeout { .. } => BuckTestStatus::Timeout,
                _ => BuckTestStatus::Fail,
            };
            let message = failure_message(last_status);
            (status, Some(message), details_for(last_status))
        }
    };

    TestResult {
        name,
        status,
        message,
        duration: Some(duration),
        details,
    }
}

/// Builds the result for a test the filter did not select, which is almost
/// always because it is `#[ignore]`d.
pub(crate) fn result_from_skipped(name: String, reason: MismatchReason) -> TestResult {
    TestResult {
        name,
        status: BuckTestStatus::Skip,
        message: Some(reason.to_string()),
        duration: None,
        details: None,
    }
}

/// Returns a note for an attempt that passed despite something notable.
///
/// A leak or a timeout the profile treats as a pass still counts as a pass, but
/// saying nothing at all would hide it: the run is green and the reason is only
/// in the configuration.
fn tolerated_message(status: &ExecuteStatus<LiveSpec>) -> Option<String> {
    match &status.result {
        ExecutionResultDescription::Leak { .. } => {
            Some("test passed but leaked handles within the leak timeout".to_owned())
        }
        ExecutionResultDescription::Timeout { .. } => {
            Some("test timed out, which this profile treats as a pass".to_owned())
        }
        _ => None,
    }
}

/// Returns the one-line summary for an attempt that failed.
///
/// Nextest has usually already worked out the interesting line, such as a panic
/// message, so prefer what it computed over anything reconstructed here.
fn failure_message(status: &ExecuteStatus<LiveSpec>) -> String {
    let message = match (&status.error_summary, &status.result) {
        (Some(summary), _) => summary.short_message.as_str(),
        (None, ExecutionResultDescription::Timeout { .. }) => {
            "test exceeded the slow timeout and was terminated"
        }
        (None, ExecutionResultDescription::Leak { .. }) => {
            "test leaked handles past the leak timeout"
        }
        (None, _) => "test failed",
    };

    match &status.result {
        ExecutionResultDescription::Fail { leaked: true, .. } => {
            format!("{message}; the test also leaked handles")
        }
        _ => message.to_owned(),
    }
}

/// Renders the diagnostic detail for an attempt.
///
/// Buck2 stores this against the result, so it is only produced for attempts
/// worth looking at -- a passing test's output would be stored for every test
/// in the repository and read for none of them.
fn details_for(status: &ExecuteStatus<LiveSpec>) -> Option<String> {
    let mut buf = String::new();

    if let Some(summary) = &status.error_summary {
        swriteln!(buf, "{}", summary.description);
    }

    match &status.output {
        ChildExecutionOutputDescription::Output { output, .. } => match output {
            ChildOutputDescription::Split { stdout, stderr } => {
                append_section(&mut buf, "stdout", stdout.as_ref());
                append_section(&mut buf, "stderr", stderr.as_ref());
            }
            ChildOutputDescription::Combined { output } => {
                append_section(&mut buf, "output", Some(output));
            }
            ChildOutputDescription::NotLoaded => {}
        },
        ChildExecutionOutputDescription::StartError(error) => {
            swriteln!(buf, "{error}");
        }
    }

    (!buf.is_empty()).then_some(buf)
}

/// Appends one captured stream, if it has anything in it.
///
/// Test output is whatever the test wrote, so it is not necessarily UTF-8;
/// Buck2's callback takes a string, so it is transcoded lossily rather than
/// dropped.
fn append_section(buf: &mut String, name: &str, output: Option<&ChildSingleOutput>) {
    let Some(output) = output.filter(|output| !output.is_empty()) else {
        return;
    };
    let text = output.as_str_lossy();
    swrite!(buf, "--- {name} ---\n{text}");
    if !text.ends_with('\n') {
        buf.push('\n');
    }
}

/// Writes `value` to standard output as one line of JSON.
pub(crate) fn write_json_line(value: &impl Serialize) -> Result<()> {
    let json = serde_json::to_string(value)?;
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "{json}")
        .and_then(|()| stdout.flush())
        .map_err(ExpectedError::ResultWrite)
}
