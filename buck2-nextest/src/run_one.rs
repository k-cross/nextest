// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Running exactly one test from one Buck2 test target.

use crate::{
    errors::{ExpectedError, Result},
    output::{
        BuckTestStatus, TestResult, display_name, result_from_finished, result_from_skipped,
        write_json_line,
    },
    pipeline::Context,
};
use nextest_session::{
    FilterBound, InputHandlerKind, NextestExitCode, NextestRunMode, ReporterBuilder, ReporterEvent,
    ReporterOutput, RunIgnored, ShowTerminalProgress, SignalHandlerKind, StructuredReporter,
    TestCaseName, TestFilter, TestFilterPatterns, TestRunnerBuilder, events::TestEventKind,
    run_to_completion,
};
use std::io::{self, BufWriter};

/// Runs one test, writing its result as the JSON Buck2's `parse_test_result`
/// reads, and returns the process exit code.
pub(crate) fn run_one(cx: &Context, test_name: TestCaseName) -> Result<i32> {
    let config = cx.load_config()?;
    let profile = cx.load_profile(&config)?;
    let ctx = cx.session_context();

    let mut patterns = TestFilterPatterns::default();
    patterns.add_exact_pattern(test_name.to_string());
    let filter = TestFilter::new(
        NextestRunMode::Test,
        RunIgnored::Default,
        patterns,
        Vec::new(),
    )?;
    let session = cx.build_session(&ctx, &profile, &filter, FilterBound::All)?;

    let mut runner_builder = TestRunnerBuilder::default();
    runner_builder.set_reserve_stdout(true);
    let runner = session.build_runner(
        runner_builder,
        Vec::new(),
        SignalHandlerKind::Standard,
        InputHandlerKind::Noop,
    )?;

    let mut stderr = BufWriter::new(io::stderr());
    let mut reporter_builder = ReporterBuilder::default();
    reporter_builder.set_disable_junit(true);
    let reporter = reporter_builder.build(
        session.test_list(),
        &profile,
        ShowTerminalProgress::No,
        ReporterOutput::Writer {
            writer: &mut stderr,
            use_unicode: false,
        },
        StructuredReporter::new(),
    );

    // The name is matched because `--test-name` lists the whole binary, and
    // every other test in it is then reported as skipped.
    let name = display_name(&cx.label, &test_name);
    let mut result: Option<TestResult> = None;
    let executed = run_to_completion(runner, reporter, false, |event| {
        let ReporterEvent::Test(event) = event else {
            return;
        };
        match &event.kind {
            TestEventKind::TestFinished {
                test_instance,
                run_statuses,
                ..
            } if *test_instance.test_name == test_name => {
                result = Some(result_from_finished(name.clone(), run_statuses));
            }
            TestEventKind::TestSkipped {
                test_instance,
                reason,
                ..
            } if *test_instance.test_name == test_name => {
                result = Some(result_from_skipped(name.clone(), *reason));
            }
            _ => {}
        }
    })?;

    let Some(result) = result else {
        let label = cx.label.clone();
        let test_name = test_name.to_string();
        return Err(match executed.cancel_reason() {
            Some(reason) => ExpectedError::RunCancelled {
                label,
                test_name,
                reason,
            },
            None => ExpectedError::TestNotFound { label, test_name },
        });
    };

    let code = match result.status {
        BuckTestStatus::Pass | BuckTestStatus::Skip => 0,
        BuckTestStatus::Fail | BuckTestStatus::Timeout => NextestExitCode::TEST_RUN_FAILED,
    };
    write_json_line(&[result])?;
    Ok(code)
}
