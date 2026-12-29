// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The command line Buck2's rule builds.
//!
//! Both commands are assembled by the `nextest_test` rule and run by Buck2 as
//! ordinary actions, so this interface is between the rule and this binary
//! rather than something a person types. The one part that has to be exactly
//! right is the shape of the run command: Buck2 appends the test's `filter` as
//! the final argument, so the command the rule emits ends with a bare
//! `--listed-test` and the appended value binds to it.

use crate::{
    convert::{TargetInput, resolve_path, to_binary_list},
    errors::{ExpectedError, Result},
    list::list,
    output::ListedTestFilter,
    pipeline::Context,
    project_root,
    run_one::{TestSelection, run_one},
};
use camino::{Utf8Path, Utf8PathBuf};
use clap::{Args, Parser, Subcommand};
use nextest_session::{PlatformLibdir, PlatformLibdirUnavailable, WriteStr};
use std::{collections::BTreeMap, fs};

/// A nextest client for Buck2's internal test runner.
#[derive(Debug, Parser)]
#[command(name = "buck2-nextest", version, about, long_about = None)]
pub struct App {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the tests in a test binary, as JSON for Buck2's listing callback.
    List(ListArgs),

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
    #[arg(long, short = 'P', env = "NEXTEST_PROFILE", value_name = "PROFILE")]
    profile: Option<String>,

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
            return Ok(Some(PlatformLibdir::from_unavailable(
                PlatformLibdirUnavailable::NOT_NEEDED,
            )));
        }
        if let Some(path) = self.rustc_libdir {
            let path = resolve_path(project_root, path);
            return Ok(Some(PlatformLibdir::from_path(path)));
        }
        let Some(path) = self.rustc_libdir_file else {
            return Ok(None);
        };
        let path = resolve_path(project_root, path);
        match fs::read(&path) {
            Ok(output) => Ok(Some(PlatformLibdir::from_rustc_stdout(Some(output)))),
            Err(error) => Err(ExpectedError::RustcLibdirReadError { path, error }),
        }
    }
}

#[derive(Debug, Args)]
struct ListArgs {
    #[command(flatten)]
    target: TargetArgs,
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
    listed_test: Option<ListedTestFilter>,

    /// The test to run, named exactly.
    ///
    /// The binary is listed first to find the test.
    #[arg(long, value_name = "NAME", allow_hyphen_values = true)]
    test_name: Option<String>,
}

impl TestArgs {
    fn into_selection(self) -> TestSelection {
        match (self.listed_test, self.test_name) {
            (Some(listed), None) => TestSelection::Listed(listed),
            (None, Some(name)) => TestSelection::Named(name),
            (listed, name) => unreachable!(
                "clap requires exactly one of --listed-test and --test-name, \
                 got {listed:?} and {name:?}"
            ),
        }
    }
}

impl App {
    /// Runs the requested command, returning the process exit code.
    pub fn exec(self, writer: &mut dyn WriteStr, cli_args: Vec<String>) -> Result<i32> {
        match self.command {
            Command::List(args) => {
                let cx = args.target.into_context()?;
                list(&cx, writer)?;
                Ok(0)
            }
            Command::Run(args) => {
                let selection = args.test.into_selection();
                let cx = args.target.into_context()?;
                run_one(&cx, selection, cli_args, writer)
            }
        }
    }
}

fn parse_listed_test(value: &str) -> Result<ListedTestFilter, String> {
    serde_json::from_str(value)
        .map_err(|error| format!("not a filter written by `buck2-nextest list`: {error}"))
}

/// Splits a `KEY=VALUE` argument, which is how Buck2's rule passes a target's
/// environment through.
///
/// The value may contain `=` and may be empty; only the first separator is
/// meaningful, since a variable name cannot contain one.
fn parse_env_pair(value: &str) -> Result<(String, String), String> {
    match value.split_once('=') {
        Some(("", _)) => Err(format!("`{value}` has an empty variable name")),
        Some((name, value)) => Ok((name.to_owned(), value.to_owned())),
        None => Err(format!("`{value}` is not of the form KEY=VALUE")),
    }
}

impl TargetArgs {
    /// Resolves the project root and converts the target into pipeline inputs.
    fn into_context(self) -> Result<Context> {
        let cwd = project_root::current_dir()?;
        let project_root = project_root::resolve(self.project_root.as_deref(), &cwd)?;
        let env: BTreeMap<String, String> = self.env.into_iter().collect();
        let rustc_libdir = self.rustc_libdir.into_libdir(&project_root)?;
        let binaries = to_binary_list(
            TargetInput {
                label: &self.label,
                program: self.program,
                leading_args: self.args,
                env,
                cwd,
                rustc_libdir,
            },
            &project_root,
        )?;

        Ok(Context {
            label: self.label,
            binaries,
            project_root,
            profile_name: self.profile,
            config_file: self.config_file,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use nextest_session::{RustTestKind, TestCaseName};

    fn parse(args: &[&str]) -> App {
        App::try_parse_from(args).expect("arguments parse")
    }

    fn parse_run(test_args: &[&str]) -> Result<RunArgs, clap::Error> {
        let args = [
            &[
                "buck2-nextest",
                "run",
                "--label",
                "root//:demo",
                "--program",
                "out/demo",
            ][..],
            test_args,
        ]
        .concat();
        let app = App::try_parse_from(args)?;
        let Command::Run(args) = app.command else {
            panic!("expected the run command");
        };
        Ok(args)
    }

    /// The shape the rule emits: `--listed-test` last, with Buck2's appended
    /// filter binding to it.
    #[test]
    fn buck2_appends_the_filter_as_the_listed_test() {
        let args = parse_run(&[
            "--listed-test",
            r#"{"name":"tests::adds_two_numbers","kind":"test","ignored":true}"#,
        ])
        .expect("arguments parse");

        assert_eq!(
            args.test.listed_test,
            Some(ListedTestFilter {
                name: TestCaseName::new("tests::adds_two_numbers"),
                kind: RustTestKind::TEST,
                ignored: true,
            })
        );
        assert_eq!(args.test.test_name, None);
        assert_eq!(args.target.label, "root//:demo");
        assert_eq!(args.target.program, "out/demo");
    }

    /// Whatever `list` writes, `run` reads back as the same test.
    #[test]
    fn a_listed_filter_round_trips() {
        let filter = ListedTestFilter {
            name: TestCaseName::new(r#"--odd "name": test"#),
            kind: RustTestKind::BENCH,
            ignored: false,
        };
        let encoded = serde_json::to_string(&filter).expect("the filter serializes");
        let args = parse_run(&["--listed-test", &encoded]).expect("arguments parse");

        assert_eq!(args.test.listed_test, Some(filter));
    }

    #[test]
    fn a_listed_test_must_be_a_filter_from_the_listing() {
        for value in [
            "tests::adds_two_numbers",
            r#"{"name":"tests::adds_two_numbers","kind":"test"}"#,
            r#"{"name":"tests::adds_two_numbers","kind":"test","ignored":false,"extra":1}"#,
        ] {
            parse_run(&["--listed-test", value])
                .expect_err(&format!("`{value}` is not a filter from the listing"));
        }
    }

    /// A test name that looks like a flag still binds as a value.
    #[test]
    fn a_test_name_may_look_like_a_flag() {
        let args = parse_run(&["--test-name", "--not-a-flag"]).expect("arguments parse");

        assert_eq!(args.test.test_name.as_deref(), Some("--not-a-flag"));
        assert_eq!(args.test.listed_test, None);
    }

    #[test]
    fn exactly_one_test_is_selected() {
        parse_run(&[]).expect_err("a test must be selected");
        parse_run(&[
            "--test-name",
            "tests::adds_two_numbers",
            "--listed-test",
            r#"{"name":"tests::adds_two_numbers","kind":"test","ignored":false}"#,
        ])
        .expect_err("only one test may be selected");
    }

    #[test]
    fn leading_args_accumulate_in_order() {
        let app = parse(&[
            "buck2-nextest",
            "list",
            "--label",
            "root//app:tests",
            "--program",
            "out/tests",
            "--arg",
            "--first",
            "--arg",
            "--second",
        ]);

        let Command::List(args) = app.command else {
            panic!("expected the list command");
        };
        assert_eq!(args.target.args, vec!["--first", "--second"]);
    }

    #[test]
    fn the_toolchain_may_pin_a_profile_and_config_file() {
        let app = parse(&[
            "buck2-nextest",
            "list",
            "--label",
            "root//:demo",
            "--program",
            "out/demo",
            "-P",
            "ci",
            "--config-file",
            "config/nextest.toml",
        ]);

        let Command::List(args) = app.command else {
            panic!("expected the list command");
        };
        assert_eq!(args.target.profile.as_deref(), Some("ci"));
        assert_eq!(
            args.target.config_file.as_ref().map(|path| path.as_str()),
            Some("config/nextest.toml")
        );
    }

    #[test]
    fn a_program_is_required() {
        App::try_parse_from(["buck2-nextest", "list", "--label", "root//:demo"])
            .expect_err("the program is required");
    }

    #[test]
    fn env_pairs_parse_and_reject_malformed_values() {
        let args = parse_run(&[
            "--env",
            "FIRST=1",
            "--env",
            "WITH_EQUALS=a=b=c",
            "--env",
            "EMPTY=",
            "--test-name",
            "tests::demo",
        ])
        .expect("valid env pairs parse");
        assert_eq!(
            args.target.env,
            vec![
                ("FIRST".to_owned(), "1".to_owned()),
                ("WITH_EQUALS".to_owned(), "a=b=c".to_owned()),
                ("EMPTY".to_owned(), String::new()),
            ]
        );

        for invalid in ["no-equals-sign", "=value"] {
            parse_run(&["--env", invalid, "--test-name", "tests::demo"])
                .expect_err(&format!("`{invalid}` is not a valid KEY=VALUE pair"));
        }
    }
}
