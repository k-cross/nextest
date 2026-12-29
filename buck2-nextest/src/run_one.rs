// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Running exactly one test from one Buck2 test target.
//!
//! This is the `command` Buck2 runs once per discovered test, with the test's
//! `filter` from the listing appended as the final argument. Buck2 schedules
//! and caches; everything within the test is nextest's, because this drives the
//! real pipeline: the profile's retries, slow-test handling, leak detection,
//! and the environment a test sees all apply exactly as they would under
//! `cargo nextest run`.
//!
//! The filter describes the test, so the binary is not listed again.

use crate::{
    errors::{ExpectedError, Result},
    output::{
        BuckTestStatus, ListedTestFilter, TestResult, result_from_finished, result_from_skipped,
        write_json_line,
    },
    pipeline::Context,
};
use nextest_session::{
    FilterBound, InputHandlerKind, NextestExitCode, NextestRunMode, Reporter, ReporterBuilder,
    ReporterEvent, ReporterOutput, RunIgnored, ShowTerminalProgress, SignalHandlerKind,
    StructuredReporter, TestCaseName, TestFilter, TestFilterPatterns, TestRunnerBuilder, WriteStr,
    events::TestEventKind, run_to_completion,
};
use std::io::{self, BufWriter};

/// The test a run is about.
#[derive(Debug)]
pub(crate) enum TestSelection {
    /// A test as `buck2-nextest list` described it.
    Listed(ListedTestFilter),

    /// A test named by hand, found by listing the binary.
    Named(String),
}

fn exact_test_filter(test_name: String) -> Result<TestFilter> {
    let mut patterns = TestFilterPatterns::default();
    patterns.add_exact_pattern(test_name);
    Ok(TestFilter::new(
        NextestRunMode::Test,
        RunIgnored::Default,
        patterns,
        Vec::new(),
    )?)
}

/// Runs one test, writing its result as the JSON Buck2's `parse_test_result`
/// reads, and returns the process exit code.
pub(crate) fn run_one(
    cx: &Context,
    selection: TestSelection,
    cli_args: Vec<String>,
    writer: &mut dyn WriteStr,
) -> Result<i32> {
    let config = cx.load_config()?;
    let profile = cx.load_profile(&config)?;
    let ctx = cx.session_context();

    let (target_name, session) = match selection {
        TestSelection::Listed(listed) => {
            let target_name = listed.name.clone();
            let filter = exact_test_filter(target_name.as_str().to_owned())?;
            let session = cx.build_session_with_known_test(
                &ctx,
                &profile,
                &filter,
                FilterBound::All,
                listed.into_test_case(),
            )?;
            (target_name, session)
        }
        TestSelection::Named(name) => {
            let target_name = TestCaseName::new(&name);
            let filter = exact_test_filter(name)?;
            let session = cx.build_session(&ctx, &profile, &filter, FilterBound::All)?;
            (target_name, session)
        }
    };

    let mut runner_builder = TestRunnerBuilder::default();
    runner_builder.set_reserve_stdout(true);

    let runner = session.build_runner(
        runner_builder,
        cli_args,
        SignalHandlerKind::Standard,
        InputHandlerKind::Noop,
    )?;

    let mut plain_stderr = BufWriter::new(io::stderr());
    let mut reporter_builder = ReporterBuilder::default();
    reporter_builder.set_disable_junit(true);

    let reporter: Reporter<'_> = reporter_builder.build(
        session.test_list(),
        &profile,
        ShowTerminalProgress::No,
        ReporterOutput::Writer {
            writer: &mut plain_stderr,
            use_unicode: false,
        },
        StructuredReporter::new(),
    );

    let mut result: Option<TestResult> = None;
    let executed = run_to_completion(runner, reporter, false, |event| {
        capture(&cx.label, target_name.as_str(), event, &mut result);
    })
    .map_err(ExpectedError::from_execute)?;

    let Some(result) = result else {
        let test_name = target_name.to_string();
        return Err(match executed.cancel_reason() {
            Some(reason) => ExpectedError::RunCancelled {
                label: cx.label.clone(),
                test_name,
                reason,
            },
            None => ExpectedError::TestNotFound {
                label: cx.label.clone(),
                test_name,
            },
        });
    };

    let status = result.status;
    write_json_line(writer, &[result])?;

    Ok(match status {
        BuckTestStatus::Pass | BuckTestStatus::Skip => 0,
        BuckTestStatus::Fail | BuckTestStatus::Timeout => NextestExitCode::TEST_RUN_FAILED,
    })
}

/// Records the result for the one test this invocation is about.
///
/// The name is matched rather than taking whatever arrives, because a test
/// named by hand is found by listing the whole binary, and every other test in
/// it is then reported as skipped. Taking the last one to arrive would answer
/// Buck2's question about one test with another test's result.
fn capture(
    label: &str,
    test_name: &str,
    event: &ReporterEvent<'_>,
    result: &mut Option<TestResult>,
) {
    let ReporterEvent::Test(event) = event else {
        return;
    };
    match &event.kind {
        TestEventKind::TestFinished {
            test_instance,
            run_statuses,
            ..
        } if test_instance.test_name.as_str() == test_name => {
            *result = Some(result_from_finished(label, *test_instance, run_statuses));
        }
        TestEventKind::TestSkipped {
            test_instance,
            reason,
            ..
        } if test_instance.test_name.as_str() == test_name => {
            *result = Some(result_from_skipped(label, *test_instance, *reason));
        }
        _ => {}
    }
}
