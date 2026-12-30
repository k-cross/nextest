// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The command line Buck2's rule builds.
//!
//! Buck2 appends a test's `filter` as the final argument of the run command, so
//! the command the rule emits ends with a bare `--listed-test`.

use crate::{
    errors::{ExpectedError, Result},
    list::list,
    pipeline::Context,
    project_root,
    run_one::run_one,
};
use camino::{Utf8Path, Utf8PathBuf};
use clap::{Args, Parser, Subcommand};
use iddqd::id_ord_map;
use nextest_session::{
    BinaryList, BuildPlatform, BuildPlatforms, NextestConfig, PackageId, PackageInfo,
    PlatformLibdir, PlatformLibdirUnavailable, RustBinaryId, RustBuildMeta, RustTestBinary,
    RustTestBinaryKind, TestBinaryInvocation, TestCaseName, UnfilteredTestCase,
};
use semver::Version;
use std::{fs, sync::Arc};

/// A nextest client for Buck2's internal test runner.
#[derive(Debug, Parser)]
#[command(name = "buck2-nextest", version, about, long_about = None)]
pub(crate) struct App {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the tests in a test binary, as JSON for Buck2's listing callback.
    List(TargetArgs),

    /// Run one test from a test binary, as JSON for Buck2's result callback.
    Run(RunArgs),
}

/// The target both commands operate on, as the rule described it.
#[derive(Debug, Args)]
struct TargetArgs {
    /// The target's label, which becomes its nextest binary ID.
    #[arg(long, value_name = "LABEL")]
    label: String,

    /// The test binary to list or run.
    #[arg(long, value_name = "PATH")]
    program: Utf8PathBuf,

    /// An argument to pass to the test binary before nextest's own.
    ///
    /// These come from the harness command the prelude rule built, so they are
    /// usually flags; `allow_hyphen_values` is what lets one be passed as a
    /// value rather than being mistaken for an argument of this binary.
    #[arg(long = "arg", value_name = "ARG", allow_hyphen_values = true)]
    args: Vec<String>,

    /// An environment variable to set for the test, as `KEY=VALUE`.
    ///
    /// These come from the target's own `env`, and are applied to the test
    /// process in both the list and run phases. They are passed here rather
    /// than set on this process so that a variable a target sets for its test
    /// cannot reconfigure nextest itself. Repeating a name keeps the last one.
    #[arg(long = "env", value_name = "KEY=VALUE", value_parser = parse_env_pair)]
    env: Vec<(String, String)>,

    /// The Buck2 project root.
    ///
    /// Defaults to the directory the action runs in, which is the project root
    /// unless the rule turned `run_from_project_root` off.
    #[arg(long, value_name = "PATH")]
    project_root: Option<Utf8PathBuf>,

    /// The nextest profile to use.
    #[arg(
        long,
        short = 'P',
        env = "NEXTEST_PROFILE",
        value_name = "PROFILE",
        default_value = NextestConfig::DEFAULT_PROFILE
    )]
    profile: String,

    /// A nextest configuration file to read instead of the default.
    #[arg(long, value_name = "PATH")]
    config_file: Option<Utf8PathBuf>,

    #[command(flatten)]
    rustc_libdir: RustcLibdirArgs,
}

#[derive(Debug, Args)]
#[group(multiple = false)]
struct RustcLibdirArgs {
    /// The directory holding the standard library the test was built with.
    #[arg(long, value_name = "PATH")]
    rustc_libdir: Option<Utf8PathBuf>,

    /// A file holding the output of `rustc --print=target-libdir`.
    #[arg(long, value_name = "PATH")]
    rustc_libdir_file: Option<Utf8PathBuf>,

    /// The test finds the standard library without a libdir.
    #[arg(long)]
    no_rustc_libdir: bool,
}

impl RustcLibdirArgs {
    fn into_libdir(self, project_root: &Utf8Path) -> Result<Option<PlatformLibdir>> {
        if self.no_rustc_libdir {
            let not_needed = PlatformLibdirUnavailable::NOT_NEEDED;
            return Ok(Some(PlatformLibdir::from_unavailable(not_needed)));
        }
        if let Some(path) = self.rustc_libdir {
            return Ok(Some(PlatformLibdir::from_path(project_root.join(path))));
        }
        let Some(path) = self.rustc_libdir_file else {
            return Ok(None);
        };
        let path = project_root.join(path);
        match fs::read(&path) {
            Ok(output) => Ok(Some(PlatformLibdir::from_rustc_stdout(Some(output)))),
            Err(error) => Err(ExpectedError::RustcLibdirRead { path, error }),
        }
    }
}

#[derive(Debug, Args)]
struct RunArgs {
    #[command(flatten)]
    target: TargetArgs,

    #[command(flatten)]
    test: TestArgs,
}

#[derive(Debug, Args)]
#[group(required = true, multiple = false)]
struct TestArgs {
    /// The test to run, as a `filter` that `buck2-nextest list` wrote.
    ///
    /// Buck2 appends this value to the rule's command. The binary is not listed
    /// again.
    #[arg(long, value_name = "FILTER", value_parser = parse_listed_test)]
    listed_test: Option<UnfilteredTestCase>,

    /// The test to run, named exactly.
    ///
    /// The binary is listed first to find the test.
    #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
    test_name: Option<String>,
}

impl App {
    /// Runs the requested command, returning the process exit code.
    pub(crate) fn exec(self) -> Result<i32> {
        match self.command {
            Command::List(target) => {
                list(&target.into_context(None)?)?;
                Ok(0)
            }
            Command::Run(RunArgs { target, test }) => {
                let test_name = match (&test.listed_test, &test.test_name) {
                    (Some(listed), None) => listed.name.clone(),
                    (None, Some(name)) => TestCaseName::new(name),
                    _ => unreachable!("clap requires exactly one of these, got {test:?}"),
                };
                run_one(&target.into_context(test.listed_test)?, test_name)
            }
        }
    }
}

fn parse_listed_test(value: &str) -> Result<UnfilteredTestCase, String> {
    serde_json::from_str(value)
        .map_err(|error| format!("not a filter written by `buck2-nextest list`: {error}"))
}

/// Splits a `KEY=VALUE` argument, whose value may contain `=` and may be empty.
fn parse_env_pair(value: &str) -> Result<(String, String), String> {
    match value.split_once('=') {
        Some(("", _)) => Err(format!("`{value}` has an empty variable name")),
        Some((name, value)) => Ok((name.to_owned(), value.to_owned())),
        None => Err(format!("`{value}` is not of the form KEY=VALUE")),
    }
}

impl TargetArgs {
    /// Converts the target into the pipeline's inputs.
    ///
    /// Nextest models a test suite as a binary belonging to a package. Buck2's
    /// equivalent is a target, so the label identifies both. The package's
    /// directory is the one Buck2 ran this action in, since the paths Buck2
    /// hands the test are relative to it.
    fn into_context(self, listed_test: Option<UnfilteredTestCase>) -> Result<Context> {
        let cwd = project_root::current_dir()?;
        let project_root = project_root::resolve(self.project_root.as_deref(), &cwd)?;

        let mut build_platforms = BuildPlatforms::new_with_no_target()?;
        if let Some(libdir) = self.rustc_libdir.into_libdir(&project_root)? {
            build_platforms.host.libdir = libdir;
        }

        let label = self.label;
        let name = label.rsplit_once(':').map_or(&*label, |(_, name)| name);
        let package = PackageInfo::new(
            PackageId::new(&*label),
            name.to_owned(),
            Version::new(0, 0, 0),
            cwd,
        );
        let binary = RustTestBinary {
            id: RustBinaryId::new(&label),
            path: project_root.join(self.program),
            package_id: label.clone(),
            kind: RustTestBinaryKind::TEST,
            name: name.to_owned(),
            build_platform: BuildPlatform::Target,
            invocation: TestBinaryInvocation {
                leading_args: self.args,
                env: self.env.into_iter().collect(),
                known_tests: listed_test.map(|test| vec![test]),
            },
        };

        Ok(Context {
            binary_list: Arc::new(BinaryList {
                rust_build_meta: RustBuildMeta::new(&project_root, &project_root, build_platforms),
                rust_binaries: vec![binary],
            }),
            packages: id_ord_map! { package },
            label,
            project_root,
            profile_name: self.profile,
            config_file: self.config_file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nextest_session::RustTestKind;

    fn parse_run(args: &[&str]) -> Result<RunArgs, clap::Error> {
        let target = ["--label", "root//app:demo", "--program", "out/demo"];
        let args = [&["buck2-nextest", "run"][..], &target, args].concat();
        match App::try_parse_from(args)?.command {
            Command::Run(args) => Ok(args),
            Command::List(_) => panic!("expected the run command"),
        }
    }

    /// Whatever `list` writes, `run` reads back as the same test.
    #[test]
    fn a_listed_filter_round_trips() {
        let test_case = UnfilteredTestCase {
            name: TestCaseName::new(r#"--odd "name": test"#),
            kind: RustTestKind::BENCH,
            ignored: true,
        };
        let filter = serde_json::to_string(&test_case).expect("the filter serializes");
        assert_eq!(
            filter,
            r#"{"name":"--odd \"name\": test","kind":"bench","ignored":true}"#
        );

        let args = parse_run(&["--listed-test", &filter]).expect("arguments parse");
        assert_eq!(args.test.listed_test, Some(test_case));
        assert_eq!(args.test.test_name, None);
    }

    #[test]
    fn malformed_arguments_are_rejected() {
        let listed = r#"{"name":"demo","kind":"test","ignored":false}"#;
        for args in [
            &[][..],
            &["--test-name", "demo", "--listed-test", listed],
            &["--listed-test", "demo"],
            &["--listed-test", r#"{"name":"demo","kind":"test"}"#],
            &[
                "--listed-test",
                r#"{"name":"demo","kind":"test","ignored":false,"extra":1}"#,
            ],
            &["--test-name", "demo", "--env", "no-equals-sign"],
            &["--test-name", "demo", "--env", "=value"],
        ] {
            parse_run(args).expect_err(&format!("{args:?} is rejected"));
        }
        App::try_parse_from(["buck2-nextest", "list", "--label", "root//app:demo"])
            .expect_err("the program is required");
    }

    #[test]
    fn arguments_become_pipeline_inputs() {
        let args = parse_run(&[
            "--project-root",
            "/project",
            "--arg",
            "--first",
            "--arg",
            "--second",
            "--env",
            "WITH_EQUALS=a=b=c",
            "--env",
            "EMPTY=",
            "-P",
            "ci",
            "--config-file",
            "config/nextest.toml",
            "--test-name",
            "--not-a-flag",
        ])
        .expect("arguments parse");
        assert_eq!(args.test.test_name.as_deref(), Some("--not-a-flag"));

        let cx = args.target.into_context(None).expect("the target converts");
        assert_eq!(cx.profile_name, "ci");
        assert_eq!(cx.config_file, Some("config/nextest.toml".into()));

        let binary = &cx.binary_list.rust_binaries[0];
        assert_eq!(binary.id.as_str(), "root//app:demo");
        assert_eq!(binary.name, "demo");
        assert_eq!(binary.path, cx.project_root.join("out/demo"));
        assert_eq!(binary.invocation.leading_args, ["--first", "--second"]);
        let env: Vec<_> = binary.invocation.env.iter().collect();
        assert_eq!(
            env,
            [
                (&"EMPTY".to_owned(), &String::new()),
                (&"WITH_EQUALS".to_owned(), &"a=b=c".to_owned()),
            ]
        );

        let package = cx.packages.iter().next().expect("the package is present");
        assert_eq!(package.id.repr(), binary.package_id);
        let cwd = project_root::current_dir().expect("the current directory is known");
        assert_eq!(
            package.manifest_dir, cwd,
            "tests run where Buck2 ran the action"
        );
    }
}
