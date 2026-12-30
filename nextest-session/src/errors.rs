// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Errors produced by the session pipeline.
//!
//! Each phase returns its natural error type rather than one merged enum, so
//! that a frontend can keep its own rendering and exit-code policy for each.

pub use nextest_filtering::errors::FiltersetParseErrors;
pub use nextest_runner::errors::{
    ConfigErrorSection, ConfigParseError, ConfigParseErrorKind, ConfigureHandleInheritanceError,
    CreateTestListError, FromMessagesError, HostPlatformDetectError, ProfileNotFound,
    TestFilterBuildError, TestRunnerBuildError, TestRunnerExecuteErrors, WriteEventError,
    WriteTestListError,
};
use thiserror::Error;

/// An error building a test list from a session's inputs.
#[derive(Debug, Error)]
pub enum SessionBuildError {
    /// Converting the binary list into test artifacts failed.
    #[error(transparent)]
    FromMessages(#[from] FromMessagesError),

    /// Building the test list failed.
    #[error(transparent)]
    CreateTestList(#[from] CreateTestListError),
}

/// An error executing a run to completion.
#[derive(Debug, Error)]
pub enum ExecuteError {
    /// Configuring how file handles are inherited failed.
    #[error(transparent)]
    ConfigureHandleInheritance(#[from] ConfigureHandleInheritanceError),

    /// The runner failed to execute tests or to report their results.
    #[error(transparent)]
    Execute(#[from] TestRunnerExecuteErrors<WriteEventError>),
}
