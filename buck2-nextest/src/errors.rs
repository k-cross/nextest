// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Error types for `buck2-nextest`.

use camino::{FromPathBufError, Utf8PathBuf};
use miette::Diagnostic;
use nextest_session::{
    ConfigStyles, NextestExitCode,
    errors::{
        ConfigParseError, ConfigParseErrorDescription, ConfigureHandleInheritanceError,
        CreateTestListError, ExecuteError, FromMessagesError, HostPlatformDetectError,
        KnownTestsBuildError, ProfileNotFound, SessionBuildError, TestFilterBuildError,
        TestRunnerBuildError, TestRunnerExecuteErrors, WriteEventError,
    },
    events::CancelReason,
};
use std::{io, result};
use swrite::{SWrite, swriteln};
use thiserror::Error;

/// The result type used throughout `buck2-nextest`.
pub type Result<T, E = ExpectedError> = result::Result<T, E>;

/// An error that is expected to occur in normal operation, and that carries an
/// exit code.
///
/// This mirrors `cargo-nextest`'s error model: these are user or environment
/// errors, as opposed to internal errors which panic.
#[derive(Debug, Diagnostic, Error)]
#[non_exhaustive]
pub enum ExpectedError {
    /// The current directory could not be determined.
    #[error("failed to determine the current directory")]
    CurrentDirError {
        /// The underlying error.
        #[source]
        error: io::Error,
    },

    /// The current directory was not valid UTF-8.
    #[error("the current directory is not valid UTF-8")]
    CurrentDirNonUtf8 {
        /// The underlying error, which carries the path.
        #[source]
        error: FromPathBufError,
    },

    /// The project root could not be made absolute.
    #[error("failed to make the project root `{path}` absolute")]
    ProjectRootAbsoluteError {
        /// The project root as it was given.
        path: Utf8PathBuf,
        /// The underlying error.
        #[source]
        error: io::Error,
    },

    /// The project root, made absolute, was not valid UTF-8.
    #[error("the project root `{path}` is not valid UTF-8 once made absolute")]
    ProjectRootNonUtf8 {
        /// The project root as it was given.
        path: Utf8PathBuf,
        /// The underlying error.
        #[source]
        error: FromPathBufError,
    },

    /// The file naming the rustc libdir could not be read.
    #[error("failed to read the rustc libdir from `{path}`")]
    RustcLibdirReadError {
        /// The path that could not be read.
        path: Utf8PathBuf,
        /// The underlying error.
        #[source]
        error: io::Error,
    },

    /// The host platform could not be determined.
    #[error("failed to detect the host platform")]
    HostPlatformDetectError {
        /// The underlying error.
        #[from]
        error: HostPlatformDetectError,
    },

    /// Nextest's configuration could not be parsed.
    #[error("failed to parse nextest configuration")]
    ConfigParseError {
        /// The underlying error.
        #[from]
        error: ConfigParseError,
    },

    /// The requested profile was not found.
    #[error("profile not found")]
    ProfileNotFound {
        /// The underlying error.
        #[from]
        error: ProfileNotFound,
    },

    /// The test filter could not be constructed.
    #[error("failed to construct test filter")]
    TestFilterBuildError {
        /// The underlying error.
        #[from]
        error: TestFilterBuildError,
    },

    /// The binary list could not be converted into test artifacts.
    #[error("failed to build the list of test binaries")]
    FromMessagesError {
        /// The underlying error.
        #[from]
        error: FromMessagesError,
    },

    /// The test list could not be created.
    #[error("failed to list tests")]
    CreateTestListError {
        /// The underlying error.
        #[from]
        error: CreateTestListError,
    },

    /// The listed test did not correspond to the target's binaries.
    #[error("failed to build a test list from the listed test")]
    KnownTestsMismatch {
        /// The underlying error.
        #[source]
        error: KnownTestsBuildError,
    },

    /// The test runner could not be built.
    #[error("failed to set up the test runner")]
    TestRunnerBuildError {
        /// The underlying error.
        #[from]
        error: TestRunnerBuildError,
    },

    /// The test named with `--test-name` was not in the binary.
    #[error("no test named `{test_name}` in `{label}`")]
    #[diagnostic(help(
        "`buck2-nextest list` shows the tests in this target, and `--test-name` must \
         match one of them exactly"
    ))]
    TestNotFound {
        /// The target the test was expected in.
        label: String,
        /// The test name that was asked for.
        test_name: String,
    },

    /// The JSON written for Buck2 could not be serialized.
    #[error("failed to serialize results for Buck2")]
    ResultSerializeError {
        /// The underlying error.
        #[from]
        error: serde_json::Error,
    },

    /// Writing reporter output failed.
    #[error("failed to write test output")]
    WriteEventError {
        /// The underlying error.
        #[source]
        error: io::Error,
    },

    /// Configuring how file handles are inherited failed.
    #[error("failed to configure handle inheritance")]
    ConfigureHandleInheritanceError {
        /// The underlying error.
        #[from]
        error: ConfigureHandleInheritanceError,
    },

    /// The runner failed to execute tests or to report their results.
    #[error("failed to execute tests")]
    TestRunExecuteError {
        /// The underlying errors.
        #[from]
        error: TestRunnerExecuteErrors<WriteEventError>,
    },

    /// The run ended before the test Buck2 asked for reported a result.
    ///
    /// The test was in the listing, so unlike [`Self::TestNotFound`] the two
    /// agree; something stopped the run first, and that cause is what the user
    /// needs to see.
    #[error("the run was cancelled ({reason}) before `{test_name}` in `{label}` reported a result")]
    #[diagnostic(help(
        "this is not a stale listing; look for the failure that cancelled the run above"
    ))]
    RunCancelled {
        /// The target the test was expected in.
        label: String,
        /// The test name that was asked for.
        test_name: String,
        /// Why the run was cancelled.
        reason: CancelReason,
    },
}

impl ExpectedError {
    pub(crate) fn from_session_build(error: SessionBuildError) -> Self {
        match error {
            SessionBuildError::FromMessages(error) => Self::FromMessagesError { error },
            SessionBuildError::CreateTestList(error) => Self::CreateTestListError { error },
        }
    }

    pub(crate) fn from_known_tests_build(error: KnownTestsBuildError) -> Self {
        match error {
            KnownTestsBuildError::Session(error) => Self::from_session_build(error),
            error @ KnownTestsBuildError::BinaryMismatch { .. } => {
                Self::KnownTestsMismatch { error }
            }
        }
    }

    pub(crate) fn from_execute(error: ExecuteError) -> Self {
        match error {
            ExecuteError::ConfigureHandleInheritance(error) => {
                Self::ConfigureHandleInheritanceError { error }
            }
            ExecuteError::Execute(error) => Self::TestRunExecuteError { error },
        }
    }

    /// Returns the process exit code for this error.
    ///
    /// These match `cargo-nextest`'s codes so that tooling can treat the two
    /// binaries alike.
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::CurrentDirError { .. }
            | Self::CurrentDirNonUtf8 { .. }
            | Self::ProjectRootAbsoluteError { .. }
            | Self::ProjectRootNonUtf8 { .. }
            | Self::RustcLibdirReadError { .. }
            | Self::HostPlatformDetectError { .. }
            | Self::ProfileNotFound { .. }
            | Self::TestFilterBuildError { .. }
            | Self::TestRunnerBuildError { .. }
            | Self::ConfigureHandleInheritanceError { .. } => NextestExitCode::SETUP_ERROR,
            Self::ConfigParseError { error } => error.exit_code(),
            Self::FromMessagesError { .. }
            | Self::CreateTestListError { .. }
            | Self::KnownTestsMismatch { .. }
            | Self::TestNotFound { .. } => NextestExitCode::TEST_LIST_CREATION_FAILED,
            Self::RunCancelled { reason, .. } => match reason {
                CancelReason::SetupScriptFailure => NextestExitCode::SETUP_SCRIPT_FAILED,
                _ => NextestExitCode::TEST_RUN_FAILED,
            },
            Self::ResultSerializeError { .. }
            | Self::WriteEventError { .. }
            | Self::TestRunExecuteError { .. } => NextestExitCode::WRITE_OUTPUT_ERROR,
        }
    }

    /// Renders the error for display on standard error.
    pub fn render(self) -> String {
        if let Self::ConfigParseError { error } = &self {
            match error.describe(ConfigStyles::default()) {
                ConfigParseErrorDescription::CompileErrors(sections) => {
                    let mut out = String::new();
                    for section in sections {
                        swriteln!(out, "error: {}", section.header);
                        for report in section.reports {
                            swriteln!(out, "{report:?}");
                        }
                    }
                    return out;
                }
                ConfigParseErrorDescription::Message(message) => {
                    return format!("error: {message}\n");
                }
                ConfigParseErrorDescription::HeaderWithSource(_) => {}
            }
        }
        format!("{:?}\n", miette::Report::new(self))
    }
}
