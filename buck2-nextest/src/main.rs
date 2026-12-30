// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A nextest client for Buck2's internal test runner.
//!
//! Buck2 discovers, schedules, and caches tests; nextest executes them. A rule
//! that returns `InternalRunnerTestInfo` names two commands, and Buck2 runs
//! both itself as ordinary actions:
//!
//! * `list`, once per test target, enumerates the tests in one test binary and
//!   writes them as the JSON that Buck2's `parse_test_listing` callback reads.
//! * `run`, once per discovered test, executes exactly one test and writes the
//!   JSON that `parse_test_result` reads.
//!
//! Buck2 owns everything spanning tests, such as scheduling, concurrency, and
//! caching. Nextest owns everything within a test, since `run` drives the real
//! `nextest-session` pipeline: a test behaves identically whether it was run by
//! Buck2 or by `cargo nextest run`.

mod cli;
mod errors;
mod list;
mod output;
mod pipeline;
mod project_root;
mod run_one;

use crate::cli::App;
use clap::Parser;
use std::{env, io, process::ExitCode};
use tracing_subscriber::{
    Layer,
    filter::{LevelFilter, Targets},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

/// Sends nextest's warnings to stderr.
///
/// Buck2 reads this process's stdout for the result JSON, and shows its stderr
/// with the test's own output.
fn init_logging() {
    let default_targets = || Targets::new().with_default(LevelFilter::INFO);
    let targets = match env::var("NEXTEST_LOG") {
        Ok(filter) if !filter.is_empty() => filter.parse::<Targets>().unwrap_or_else(|error| {
            eprintln!("ignoring NEXTEST_LOG, which could not be parsed: {error}");
            default_targets()
        }),
        _ => default_targets(),
    };

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(io::stderr)
                .without_time()
                .with_target(false)
                .with_filter(targets),
        )
        .init();
}

fn main() -> ExitCode {
    init_logging();
    let code = App::parse().exec().unwrap_or_else(|error| {
        let code = error.exit_code();
        eprint!("{}", error.render());
        code
    });
    ExitCode::from(code as u8)
}
