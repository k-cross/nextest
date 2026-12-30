// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Error types for `buck2-nextest`.

use camino::Utf8PathBuf;
use miette::Diagnostic;
use nextest_session::{
    ConfigStyles, NextestExitCode,
    errors::{
        ConfigParseError, ExecuteError, HostPlatformDetectError, ProfileNotFound,
        SessionBuildError, TestFilterBuildError, TestRunnerBuildError,
    },
    events::CancelReason,
};
use std::{io, result};
use swrite::{SWrite, swriteln};
use thiserror::Error;

pub(crate) type Result<T, E = ExpectedError> = result::Result<T, E>;

/// A user or environment error, which carries an exit code.
#[derive(Debug, Diagnostic, Error)]
pub(crate) enum ExpectedError {
    #[error("failed to determine the current directory")]
    CurrentDir(#[source] io::Error),

    #[error("failed to make the project root `{path}` absolute")]
    ProjectRootAbsolute {
        path: Utf8PathBuf,
        #[source]
        error: io::Error,
    },

    #[error("failed to read the rustc libdir from `{path}`")]
    RustcLibdirRead {
        path: Utf8PathBuf,
        #[source]
        error: io::Error,
    },

    #[error("failed to detect the host platform")]
    HostPlatformDetect(#[from] HostPlatformDetectError),

    #[error("failed to parse nextest configuration")]
    ConfigParse(#[from] ConfigParseError),

    #[error("profile not found")]
    ProfileNotFound(#[from] ProfileNotFound),

    #[error("failed to construct test filter")]
    TestFilterBuild(#[from] TestFilterBuildError),

    #[error("failed to list tests")]
    SessionBuild(#[from] SessionBuildError),

    #[error("failed to set up the test runner")]
    TestRunnerBuild(#[from] TestRunnerBuildError),

    #[error("no test named `{test_name}` in `{label}`")]
    #[diagnostic(help(
        "`buck2-nextest list` shows the tests in this target, and `--test-name` must \
         match one of them exactly"
    ))]
    TestNotFound { label: String, test_name: String },

    #[error("failed to serialize results for Buck2")]
    ResultSerialize(#[from] serde_json::Error),

    #[error("failed to write results for Buck2")]
    ResultWrite(#[source] io::Error),

    #[error("failed to execute tests")]
    Execute(#[from] ExecuteError),

    /// Unlike with [`Self::TestNotFound`], the test exists, but something
    /// stopped the run before it reported a result.
    #[error(
        "the run was cancelled ({}) before `{test_name}` in `{label}` reported a result",
        .reason.to_static_str()
    )]
    #[diagnostic(help(
        "this is not a stale listing; look for the failure that cancelled the run above"
    ))]
    RunCancelled {
        label: String,
        test_name: String,
        reason: CancelReason,
    },
}

impl ExpectedError {
    /// Returns the process exit code for this error, matching `cargo-nextest`'s.
    pub(crate) fn exit_code(&self) -> i32 {
        match self {
            Self::CurrentDir(_)
            | Self::ProjectRootAbsolute { .. }
            | Self::RustcLibdirRead { .. }
            | Self::HostPlatformDetect(_)
            | Self::ProfileNotFound(_)
            | Self::TestFilterBuild(_)
            | Self::TestRunnerBuild(_)
            | Self::Execute(ExecuteError::ConfigureHandleInheritance(_)) => {
                NextestExitCode::SETUP_ERROR
            }
            Self::ConfigParse(error) => error.exit_code(),
            Self::SessionBuild(_) | Self::TestNotFound { .. } => {
                NextestExitCode::TEST_LIST_CREATION_FAILED
            }
            Self::RunCancelled {
                reason: CancelReason::SetupScriptFailure,
                ..
            } => NextestExitCode::SETUP_SCRIPT_FAILED,
            Self::RunCancelled { .. } => NextestExitCode::TEST_RUN_FAILED,
            Self::ResultSerialize(_)
            | Self::ResultWrite(_)
            | Self::Execute(ExecuteError::Execute(_)) => NextestExitCode::WRITE_OUTPUT_ERROR,
        }
    }

    /// Renders the error for display on standard error.
    pub(crate) fn render(self) -> String {
        let sections = match &self {
            Self::ConfigParse(error) => error.describe(ConfigStyles::default()),
            _ => None,
        };
        let Some(sections) = sections else {
            return format!("{:?}\n", miette::Report::new(self));
        };

        let mut out = String::new();
        for section in sections {
            swriteln!(out, "error: {}", section.header);
            for report in section.reports {
                swriteln!(out, "{report:?}");
            }
        }
        out
    }
}
