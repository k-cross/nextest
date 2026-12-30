// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Extra details for invoking a test binary.

use crate::list::UnfilteredTestCase;
use nextest_metadata::RustBinaryId;
use std::collections::BTreeMap;
use tracing::warn;

/// Extra details for invoking a test binary, beyond its path.
///
/// Cargo-built binaries are invoked directly, and use the default, empty value.
/// Other build systems may describe a test as a launcher with arguments and an
/// environment of its own.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TestBinaryInvocation {
    /// Arguments placed between the binary path and nextest's libtest
    /// arguments.
    pub leading_args: Vec<String>,

    /// Environment variables applied in both the list and run phases.
    ///
    /// These take priority over Cargo's `[env]` configuration, but are
    /// overridden by wrapper script environments and by the variables nextest
    /// sets for every test process. A value for the dynamic library search
    /// path is kept, with the build's library directories placed ahead of it.
    pub env: BTreeMap<String, String>,

    /// The binary's tests, if they're already known, in which case the binary
    /// isn't executed to list them.
    ///
    /// Nothing checks that these exist. One that doesn't is still run, and
    /// libtest then runs nothing and succeeds.
    pub known_tests: Option<Vec<UnfilteredTestCase>>,
}

impl TestBinaryInvocation {
    /// Warns if this invocation is about to be lost in a serialized summary.
    ///
    /// `nextest-metadata`'s summary types have no place for an invocation, and
    /// giving them one is a breaking change to that crate's stable API.
    pub(crate) fn warn_if_unrepresentable(&self, binary_id: &RustBinaryId) {
        if *self != Self::default() {
            warn!(
                "invocation details for `{binary_id}` are not serialized, so a test list read \
                 back from this output will invoke it without them"
            );
        }
    }
}
