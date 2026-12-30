// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The session itself: a test list, and running it to completion.

use crate::{
    context::SessionContext,
    errors::{ExecuteError, SessionBuildError},
    input::{SessionInputs, TestListOptions},
};
use nextest_runner::{
    config::core::EvaluatableProfile,
    errors::TestRunnerBuildError,
    input::InputHandlerKind,
    list::{RustTestArtifact, TestExecuteContext, TestList},
    reporter::{
        Reporter, ReporterStats,
        events::{CancelReason, FinalRunStats, ReporterEvent, RunFinishedStats, RunOutcome},
    },
    runner::{TestRunner, TestRunnerBuilder, configure_handle_inheritance},
    signal::SignalHandlerKind,
    test_filter::TestFilter,
};

/// A test list built from a build system's inputs, ready to write out or run.
///
/// This owns the middle of the pipeline: building it enumerates the tests, and
/// [`build_runner`](Self::build_runner) turns the result into a runner.
/// Reporter construction stays with the frontend, because a
/// [`ReporterOutput`](nextest_runner::reporter::ReporterOutput) borrows its
/// writer invariantly and so must be built next to it.
pub struct TestSession<'a> {
    ctx: &'a SessionContext,
    profile: &'a EvaluatableProfile<'a>,
    test_list: TestList<'a>,
}

impl<'a> TestSession<'a> {
    /// Builds the test list from the session's inputs.
    ///
    /// This is the phase that executes each test binary to enumerate its
    /// tests, except for binaries with
    /// [`known_tests`](crate::TestBinaryInvocation::known_tests).
    pub fn build(
        ctx: &'a SessionContext,
        profile: &'a EvaluatableProfile<'a>,
        inputs: SessionInputs<'a>,
        test_filter: &TestFilter,
        options: TestListOptions<'_>,
    ) -> Result<Self, SessionBuildError> {
        let path_mapper = &inputs.path_mapper;
        let workspace_root = path_mapper
            .new_workspace_root()
            .map_or(inputs.workspace_root, ToOwned::to_owned);
        let rust_build_meta = inputs.binary_list.rust_build_meta.map_paths(path_mapper);
        let artifacts = RustTestArtifact::from_binary_list(
            inputs.packages,
            inputs.binary_list,
            &rust_build_meta,
            path_mapper,
            options.platform_filter,
        )?;

        let test_list = TestList::new(
            &TestExecuteContext {
                run_id: ctx.run_id,
                version_env_vars: &ctx.version_env_vars,
                profile_name: profile.name(),
                double_spawn: &ctx.double_spawn,
                target_runner: &ctx.target_runner,
            },
            artifacts,
            rust_build_meta,
            test_filter,
            options.partitioner_builder,
            workspace_root,
            inputs.env,
            profile,
            options.filter_bound,
            options.list_threads,
            options.progress,
        )?;

        Ok(Self {
            ctx,
            profile,
            test_list,
        })
    }

    /// Returns the test list.
    pub fn test_list(&self) -> &TestList<'a> {
        &self.test_list
    }

    /// Builds a runner for the session's tests.
    pub fn build_runner(
        &'a self,
        runner_builder: TestRunnerBuilder,
        cli_args: Vec<String>,
        signal_handler: SignalHandlerKind,
        input_handler: InputHandlerKind,
    ) -> Result<TestRunner<'a>, TestRunnerBuildError> {
        runner_builder.build(
            self.ctx.run_id,
            self.ctx.version_env_vars.clone(),
            &self.test_list,
            self.profile,
            cli_args,
            signal_handler,
            input_handler,
            self.ctx.double_spawn.clone(),
            self.ctx.target_runner.clone(),
        )
    }
}

/// What a completed run produced.
#[derive(Debug)]
pub struct ExecutedRun {
    /// The outcome of the run.
    pub outcome: RunOutcome,

    /// What the reporter accumulated along the way.
    pub reporter_stats: ReporterStats,
}

impl ExecutedRun {
    /// Returns the reason the run was cancelled, if it was.
    pub fn cancel_reason(&self) -> Option<CancelReason> {
        match self.reporter_stats.run_finished.as_ref()?.stats {
            RunFinishedStats::Single(stats) => stats.cancel_reason,
            RunFinishedStats::Stress(stats) => match stats.last_final_stats {
                FinalRunStats::Cancelled { reason, .. } => reason,
                FinalRunStats::NoTestsRun
                | FinalRunStats::Success
                | FinalRunStats::Failed { .. } => None,
            },
        }
    }
}

/// Runs the tests to completion, showing every event to `observer` and then
/// the reporter.
///
/// Consumes the reporter and calls its `finish`, so a frontend cannot forget
/// to.
pub fn run_to_completion<'a>(
    runner: TestRunner<'a>,
    mut reporter: Reporter<'a>,
    no_capture: bool,
    mut observer: impl FnMut(&ReporterEvent<'a>) + Send,
) -> Result<ExecutedRun, ExecuteError> {
    configure_handle_inheritance(no_capture)?;
    let outcome = runner.try_execute(|event| {
        observer(&event);
        reporter.report_event(event)
    })?;
    let reporter_stats = reporter.finish();
    Ok(ExecutedRun {
        outcome,
        reporter_stats,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::load_config;
    use camino_tempfile::Utf8TempDir;
    use guppy::PackageId;
    use iddqd::id_ord_map;
    use nextest_filtering::ParseContext;
    use nextest_metadata::{
        BuildPlatform, FilterMatch, MismatchReason, RustBinaryId, RustTestBinaryKind, RustTestKind,
        TestCaseName,
    };
    use nextest_runner::{
        cargo_config::EnvironmentMap,
        config::core::NextestConfig,
        helpers::{ShowTerminalProgress, ThemeCharacters},
        list::{
            BinaryList, ListProgressOptions, PackageInfo, RustBuildMeta, RustTestBinary,
            TestBinaryInvocation, UnfilteredTestCase,
        },
        platform::BuildPlatforms,
        reporter::ShowProgress,
        reuse_build::PathMapper,
        run_mode::NextestRunMode,
        test_filter::{FilterBound, RunIgnored},
    };
    use quick_junit::ReportUuid;
    use semver::Version;
    use std::{collections::BTreeMap, sync::Arc};

    #[test]
    fn known_tests_are_filtered_without_executing_binaries() {
        const PACKAGE_ID: &str = "root//:package";

        let dir = Utf8TempDir::new().expect("created temp dir");
        let root = dir.path();
        let program = root.join("does-not-exist");
        assert!(!program.exists(), "{program} must not exist");

        let known_test = |name: &str, ignored| UnfilteredTestCase {
            name: TestCaseName::new(name),
            kind: RustTestKind::TEST,
            ignored,
        };
        let build_platforms =
            BuildPlatforms::new_with_no_target().expect("the host platform is detected");
        let binary_list = Arc::new(BinaryList {
            rust_build_meta: RustBuildMeta::new(root, root, build_platforms.clone()),
            rust_binaries: vec![RustTestBinary {
                id: RustBinaryId::new("binary"),
                path: program,
                package_id: PACKAGE_ID.to_owned(),
                kind: RustTestBinaryKind::TEST,
                name: "binary".to_owned(),
                build_platform: BuildPlatform::Target,
                invocation: TestBinaryInvocation {
                    known_tests: Some(vec![
                        known_test("runs", false),
                        known_test("is_ignored", true),
                    ]),
                    ..Default::default()
                },
            }],
        });
        let packages = id_ord_map! {
            PackageInfo::new(
                PackageId::new(PACKAGE_ID),
                "package".to_owned(),
                Version::new(0, 0, 0),
                root.to_owned(),
            ),
        };
        let config = load_config(root, &ParseContext::without_graph(), None, &[])
            .expect("the default config is valid");
        let profile = config
            .profile(NextestConfig::DEFAULT_PROFILE)
            .expect("the default profile exists")
            .apply_build_platforms(&build_platforms);

        let ctx = SessionContext::simple(ReportUuid::new_v4(), Version::new(0, 0, 0));
        let session = TestSession::build(
            &ctx,
            &profile,
            SessionInputs {
                binary_list,
                packages: &packages,
                workspace_root: root.to_owned(),
                env: EnvironmentMap::empty(),
                path_mapper: PathMapper::noop(),
            },
            &TestFilter::default_set(NextestRunMode::Test, RunIgnored::Default),
            TestListOptions {
                partitioner_builder: None,
                platform_filter: None,
                filter_bound: FilterBound::All,
                list_threads: 1,
                progress: ListProgressOptions::new(
                    ShowProgress::default(),
                    ShowTerminalProgress::No,
                    ThemeCharacters::default(),
                    false,
                ),
            },
        )
        .expect("the session builds without executing the binary");

        let filter_matches: BTreeMap<&str, FilterMatch> = session
            .test_list()
            .iter_tests()
            .map(|test| (test.name.as_str(), test.test_info.filter_match))
            .collect();
        let ignored = FilterMatch::Mismatch {
            reason: MismatchReason::Ignored,
        };
        assert_eq!(
            filter_matches,
            BTreeMap::from([("is_ignored", ignored), ("runs", FilterMatch::Matches)]),
        );
    }
}
