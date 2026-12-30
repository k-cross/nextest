// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Runs the example project under a real Buck2.
//!
//! This is the half of the contract `cli.rs` cannot reach: that the rule
//! library builds, that Buck2 accepts the `InternalRunnerTestInfo` it returns,
//! and that the JSON the two commands write is what Buck2's callbacks parse
//! back out.
//!
//! It is opt-in, because the rule library needs the 2026-11-01 release of Buck2
//! or later. Set `BUCK2_NEXTEST_RUN_EXAMPLE=1` if `buck2` on `PATH` is at least
//! that new.

use camino::Utf8Path;
use std::{env, iter, path::PathBuf, process::Command};

/// The environment variable that opts in to these tests.
const OPT_IN: &str = "BUCK2_NEXTEST_RUN_EXAMPLE";

/// Runs `buck2 test` in the example project with this binary on `PATH`.
fn check_example(target: &str, expected_code: i32, expected: &[&str]) {
    if env::var_os(OPT_IN).is_none() {
        eprintln!("skipping: set {OPT_IN}=1 to run the example under Buck2");
        return;
    }

    let binary = Utf8Path::new(env!("CARGO_BIN_EXE_buck2-nextest"));
    let binary_dir = binary.parent().expect("the binary is in a directory");
    let existing = env::var_os("PATH").unwrap_or_default();
    let dirs = iter::once(PathBuf::from(binary_dir)).chain(env::split_paths(&existing));
    let path = env::join_paths(dirs).expect("no PATH entry contains the path separator");

    let output = Command::new("buck2")
        .current_dir(Utf8Path::new(env!("CARGO_MANIFEST_DIR")).join("buck"))
        .args(["test", target])
        .env("PATH", path)
        .output()
        .expect("buck2 runs");
    let stderr = String::from_utf8_lossy(&output.stderr);

    assert_eq!(output.status.code(), Some(expected_code), "{stderr}");
    for message in expected {
        assert!(stderr.contains(message), "`{message}` in:\n{stderr}");
    }
}

/// The example's tests all pass, bar the one that is ignored.
#[test]
fn the_example_project_passes() {
    check_example("//example/...", 0, &["Pass 6", "Skip 1"]);
}

/// Labels reach Buck2, so its own filtering still applies to these targets.
#[test]
fn buck2_can_filter_the_example_by_target() {
    check_example("//example:demo-integration-test", 0, &["Pass 3"]);
}

/// A real failure is reported as one, with the exit code Buck2 uses for it.
#[test]
fn buck2_reports_a_failing_test() {
    check_example("//example-failure/...", 32, &["Fail 1", "always_fails"]);
}
