// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Driving the `nextest-session` pipeline for one Buck2 target.

use crate::errors::Result;
use camino::Utf8PathBuf;
use iddqd::IdOrdMap;
use nextest_session::{
    BinaryList, EnvironmentMap, EvaluatableProfile, FilterBound, ListProgressOptions,
    NextestConfig, PackageInfo, ParseContext, PathMapper, SessionContext, SessionInputs,
    ShowProgress, ShowTerminalProgress, TestFilter, TestListOptions, TestSession, ThemeCharacters,
    force_or_new_run_id, load_config,
};
use semver::Version;
use std::{
    io::{self, IsTerminal},
    sync::Arc,
};

/// Everything both modes need to reach the pipeline.
#[derive(Debug)]
pub(crate) struct Context {
    /// The target's label, which is also its binary ID and package ID.
    pub(crate) label: String,

    /// The target's one test binary.
    pub(crate) binary_list: Arc<BinaryList>,

    /// The package the binary belongs to.
    pub(crate) packages: IdOrdMap<PackageInfo>,

    /// The Buck2 project root.
    pub(crate) project_root: Utf8PathBuf,

    /// The nextest profile to use.
    pub(crate) profile_name: String,

    /// A path to a nextest configuration file, if one was given.
    pub(crate) config_file: Option<Utf8PathBuf>,
}

impl Context {
    /// Loads nextest's configuration from the project root.
    pub(crate) fn load_config(&self) -> Result<NextestConfig> {
        let pcx = ParseContext::without_graph();
        let config_file = self.config_file.as_deref();
        Ok(load_config(&self.project_root, &pcx, config_file, &[])?)
    }

    /// Looks up and resolves the profile to run under.
    pub(crate) fn load_profile<'cfg>(
        &self,
        config: &'cfg NextestConfig,
    ) -> Result<EvaluatableProfile<'cfg>> {
        Ok(config
            .profile(&self.profile_name)?
            .apply_build_platforms(&self.binary_list.rust_build_meta.build_platforms))
    }

    /// Builds the context a session runs under.
    ///
    /// Each test is its own invocation, so sharing a run ID across a whole
    /// `buck2 test` means setting `NEXTEST_RUN_ID` on the rule's `env`.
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
        let inputs = SessionInputs {
            binary_list: self.binary_list.clone(),
            packages: &self.packages,
            workspace_root: self.project_root.clone(),
            env: EnvironmentMap::empty(),
            path_mapper: PathMapper::noop(),
        };
        let options = TestListOptions {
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
        };
        Ok(TestSession::build(ctx, profile, inputs, filter, options)?)
    }
}
