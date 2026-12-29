// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Driving the `nextest-session` pipeline for one Buck2 target.
//!
//! The pipeline itself -- configuration, profiles, listing, running, and the
//! exit-code policy -- is `nextest-session`'s. This module supplies the inputs
//! and holds the pieces both modes need, so that listing a target and running
//! one of its tests read configuration the same way and agree about what the
//! tests are called.

use crate::{
    convert::Buck2BinaryList,
    errors::{ExpectedError, Result},
};
use camino::Utf8PathBuf;
use iddqd::id_ord_map;
use nextest_session::{
    EnvironmentMap, EvaluatableProfile, FilterBound, KnownTestListOptions, ListProgressOptions,
    NextestConfig, ParseContext, PathMapper, RustBinaryId, SessionContext, SessionInputs,
    ShowProgress, ShowTerminalProgress, TestFilter, TestListOptions, TestSession, ThemeCharacters,
    UnfilteredTestCase, force_or_new_run_id, load_config,
};
use semver::Version;
use std::{
    collections::BTreeMap,
    io::{self, IsTerminal},
};

/// Everything both modes need to reach the pipeline.
#[derive(Debug)]
pub(crate) struct Context {
    /// The target's label, which is also its binary ID.
    pub(crate) label: String,

    /// The converted binary and its package.
    pub(crate) binaries: Buck2BinaryList,

    /// The Buck2 project root.
    pub(crate) project_root: Utf8PathBuf,

    /// The nextest profile to use.
    pub(crate) profile_name: Option<String>,

    /// A path to a nextest configuration file, if one was given.
    pub(crate) config_file: Option<Utf8PathBuf>,
}

impl Context {
    /// Loads nextest's configuration from the project root.
    pub(crate) fn load_config(&self) -> Result<NextestConfig> {
        let pcx = ParseContext::without_graph();
        Ok(load_config(
            &self.project_root,
            &pcx,
            self.config_file.as_deref(),
            &[],
        )?)
    }

    /// Looks up and resolves the profile to run under.
    pub(crate) fn load_profile<'cfg>(
        &self,
        config: &'cfg NextestConfig,
    ) -> Result<EvaluatableProfile<'cfg>> {
        let name = self
            .profile_name
            .as_deref()
            .unwrap_or(NextestConfig::DEFAULT_PROFILE);
        let early_profile = config.profile(name)?;
        Ok(early_profile
            .apply_build_platforms(&self.binaries.binary_list.rust_build_meta.build_platforms))
    }

    /// Builds the context a session runs under.
    ///
    /// `force_or_new_run_id` honours `NEXTEST_RUN_ID` when it is set. Buck2 runs
    /// every test in its own action rather than as part of one nextest run, so
    /// each invocation would otherwise mint an ID of its own; setting the
    /// variable on the rule's `env` is what makes a whole `buck2 test` share
    /// one.
    pub(crate) fn session_context(&self) -> SessionContext {
        SessionContext::simple(
            force_or_new_run_id(),
            Version::parse(env!("CARGO_PKG_VERSION")).expect("crate version is valid semver"),
        )
    }

    /// Enumerates the binary's tests, producing a session to list or run.
    pub(crate) fn build_session<'a>(
        &'a self,
        ctx: &'a SessionContext,
        profile: &'a EvaluatableProfile<'a>,
        filter: &TestFilter,
        filter_bound: FilterBound,
    ) -> Result<TestSession<'a>> {
        TestSession::build(
            ctx,
            profile,
            self.session_inputs(),
            filter,
            TestListOptions {
                partitioner_builder: None,
                platform_filter: None,
                filter_bound,
                list_threads: 1,
                progress: ListProgressOptions::new(
                    ShowProgress::default(),
                    ShowTerminalProgress::No,
                    ThemeCharacters::default(),
                    io::stderr().is_terminal(),
                ),
            },
        )
        .map_err(ExpectedError::from_session_build)
    }

    /// Produces a session for `test_case` without listing the binary.
    pub(crate) fn build_session_with_known_test<'a>(
        &'a self,
        ctx: &'a SessionContext,
        profile: &'a EvaluatableProfile<'a>,
        filter: &TestFilter,
        filter_bound: FilterBound,
        test_case: UnfilteredTestCase,
    ) -> Result<TestSession<'a>> {
        let known_tests =
            BTreeMap::from([(RustBinaryId::new(&self.label), id_ord_map! { test_case })]);

        TestSession::build_with_known_tests(
            ctx,
            profile,
            self.session_inputs(),
            known_tests,
            filter,
            KnownTestListOptions {
                partitioner_builder: None,
                platform_filter: None,
                filter_bound,
            },
        )
        .map_err(ExpectedError::from_known_tests_build)
    }

    fn session_inputs(&self) -> SessionInputs<'_> {
        SessionInputs {
            binary_list: self.binaries.binary_list.clone(),
            packages: &self.binaries.packages,
            workspace_root: self.project_root.clone(),
            env: EnvironmentMap::empty(),
            path_mapper: PathMapper::noop(),
        }
    }
}
