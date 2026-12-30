// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! End-to-end tests for the two commands Buck2 runs, against a real libtest
//! harness.
//!
//! Buck2 itself is not involved: `buck2_example.rs` covers its half.

use camino::Utf8PathBuf;
use camino_tempfile::Utf8TempDir;
use nextest_session::NextestExitCode;
use serde_json::{Value, json};
use std::{
    env, fs,
    process::{Command, Output},
};

/// A libtest harness with one test of each interesting shape.
///
/// `flaky` fails until its marker file exists, so it passes on a retry and only
/// on a retry.
static HARNESS_SOURCE: &str = r#"
pub fn add(a: i32, b: i32) -> i32 { a + b }

#[cfg(test)]
mod tests {
    #[test]
    fn passes() { assert_eq!(super::add(2, 2), 4); }

    #[test]
    fn fails() { panic!("the distinctive panic message"); }

    #[test]
    #[ignore]
    fn is_ignored() {}

    #[test]
    fn reads_target_env() {
        assert_eq!(
            std::env::var("BUCK2_NEXTEST_TARGET_ENV").as_deref(),
            Ok("from=the=target"),
        );
    }

    #[test]
    fn flaky() {
        let marker = std::env::var("BUCK2_NEXTEST_FLAKY_MARKER")
            .expect("the marker path is set");
        if std::path::Path::new(&marker).exists() {
            return;
        }
        std::fs::write(&marker, "1").expect("the marker is written");
        panic!("failing until the marker exists");
    }
}
"#;

/// The label the fixture is always run under.
const LABEL: &str = "root//app:harness";

/// A Buck2 project root holding a compiled harness.
///
/// Each test gets its own, so that tests running concurrently cannot race over
/// the compiled binary or a marker file.
struct Fixture {
    /// Kept so the directory outlives the test.
    _dir: Utf8TempDir,
    root: Utf8PathBuf,
    program: Utf8PathBuf,
}

impl Fixture {
    /// Builds a project root whose `.config/nextest.toml` is `config`.
    fn new(config: &str) -> Self {
        Self::with_rustc_args(config, &[])
    }

    fn with_rustc_args(config: &str, rustc_args: &[&str]) -> Self {
        let dir = Utf8TempDir::new().expect("a temporary directory");
        let root = dir.path().to_owned();
        fs::write(root.join(".buckroot"), "").expect("the buckroot is written");
        fs::create_dir(root.join(".config")).expect("the config directory is created");

        let source = root.join("harness.rs");
        fs::write(&source, HARNESS_SOURCE).expect("the harness source is written");
        let program = root.join(format!("harness{}", env::consts::EXE_SUFFIX));
        let output = rustc()
            .args(["--edition=2024", "--test", source.as_str()])
            .args(["-o", program.as_str()])
            .args(rustc_args)
            .output()
            .expect("rustc runs");
        assert!(output.status.success(), "it compiles: {}", stderr(&output));

        let fixture = Self {
            _dir: dir,
            root,
            program,
        };
        fixture.write_config(config);
        fixture
    }

    fn write_config(&self, config: &str) {
        fs::write(self.root.join(".config/nextest.toml"), config).expect("the config is written");
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_buck2-nextest"));
        command
            .current_dir(&self.root)
            .args(args)
            .args(["--label", LABEL, "--program", self.program.as_str()])
            .env_remove("NEXTEST_PROFILE")
            .env("BUCK2_NEXTEST_FLAKY_MARKER", self.root.join("flaky.marker"));
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        output(&mut self.command(args))
    }

    /// Lists the harness, returning the test names.
    fn listed_names(&self, args: &[&str]) -> Vec<String> {
        parse(&self.run(&[&["list"], args].concat()))
            .iter()
            .map(|test| decoded_filter(test)["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Returns the `filter` a test is listed with. This uses the default
    /// profile, so tests that a profile's default filter drops can still be
    /// asked for.
    fn listed_filter(&self, test_name: &str) -> String {
        parse(&self.run(&["list"]))
            .iter()
            .find(|test| decoded_filter(test)["name"] == test_name)
            .and_then(|test| Some(test["filter"].as_str()?.to_owned()))
            .unwrap_or_else(|| panic!("`{test_name}` is listed"))
    }

    /// Runs one test the way Buck2 does, via the listing's `filter`.
    fn run_test(&self, test_name: &str, args: &[&str]) -> (Value, i32) {
        self.run_filter(&self.listed_filter(test_name), args)
    }

    fn run_filter(&self, filter: &str, args: &[&str]) -> (Value, i32) {
        single_result(&self.run(&[&["run"], args, &["--listed-test", filter]].concat()))
    }

    fn run_named_test(&self, test_name: &str) -> (Value, i32) {
        single_result(&self.run(&["run", "--test-name", test_name]))
    }
}

fn rustc() -> Command {
    Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
}

fn output(command: &mut Command) -> Output {
    command.output().expect("buck2-nextest runs")
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn exit_code(output: &Output) -> i32 {
    output.status.code().expect("the process was not signalled")
}

fn parse(output: &Output) -> Vec<Value> {
    serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("stdout is JSON: {error}\n{}", stderr(output)))
}

fn single_result(output: &Output) -> (Value, i32) {
    let mut results = parse(output);
    assert_eq!(results.len(), 1, "exactly one result: {results:?}");
    (results.remove(0), exit_code(output))
}

fn decoded_filter(test: &Value) -> Value {
    let filter = test["filter"].as_str().expect("the filter is a string");
    serde_json::from_str(filter).expect("the filter is JSON")
}

/// Only the ignored test has a preset status, with the message that running it
/// would report.
#[test]
fn lists_every_test_including_ignored_ones() {
    let fixture = Fixture::new("");
    let (skipped, _) = fixture.run_test("tests::is_ignored", &[]);

    let mut listed = parse(&fixture.run(&["list"]));
    for test in &mut listed {
        test["filter"] = decoded_filter(test);
    }

    let entry = |name: &str, ignored: bool| {
        json!({
            "name": format!("{LABEL} - {name}"),
            "filter": {"name": name, "kind": "test", "ignored": ignored},
        })
    };
    let mut ignored = entry("tests::is_ignored", true);
    ignored["status"] = "SKIP".into();
    ignored["message"] = skipped["message"].clone();
    assert_eq!(
        listed,
        [
            entry("tests::fails", false),
            entry("tests::flaky", false),
            ignored,
            entry("tests::passes", false),
            entry("tests::reads_target_env", false),
        ]
    );
}

/// Naming a test by hand lists the whole binary and reports every other test as
/// skipped, so the result must be matched to the test asked for.
#[test]
fn listed_and_named_tests_report_the_same_result() {
    let fixture = Fixture::new("");
    for (test_name, status, expected_code) in [
        ("tests::passes", "PASS", 0),
        ("tests::fails", "FAIL", NextestExitCode::TEST_RUN_FAILED),
        ("tests::is_ignored", "SKIP", 0),
    ] {
        for (result, code) in [
            fixture.run_test(test_name, &[]),
            fixture.run_named_test(test_name),
        ] {
            assert_eq!(result["name"], format!("{LABEL} - {test_name}"));
            assert_eq!(result["status"], status, "{result}");
            assert_eq!(code, expected_code, "{result}");

            let details = result["details"].as_str().unwrap_or_default();
            assert_eq!(result["duration"].is_number(), status != "SKIP", "{result}");
            assert_eq!(result["message"].is_string(), status != "PASS", "{result}");
            assert_eq!(
                details.contains("the distinctive panic message"),
                status == "FAIL",
                "only a failure carries the test's output: {result}"
            );
        }
    }
}

/// The default filter shapes what Buck2 is told exists, but must not be applied
/// again to a test that Buck2 is waiting for a result about.
#[test]
fn the_default_filter_only_applies_to_the_listing() {
    let fixture = Fixture::new("[profile.narrowed]\ndefault-filter = 'test(=tests::passes)'\n");
    assert_eq!(fixture.listed_names(&["-P", "narrowed"]), ["tests::passes"]);

    let (result, _) = fixture.run_test("tests::fails", &["-P", "narrowed"]);
    assert_eq!(result["status"], "FAIL");
}

/// Checking would mean listing the binary again, and libtest runs nothing and
/// succeeds for an unknown name. Buck2 lists and runs the same binary, so in
/// practice the two agree.
#[test]
fn a_listed_test_is_trusted_to_exist() {
    let fixture = Fixture::new("");
    let filter = json!({"name": "tests::does_not_exist", "kind": "test", "ignored": false});
    let (result, code) = fixture.run_filter(&filter.to_string(), &[]);
    assert_eq!((result["status"].as_str(), code), (Some("PASS"), 0));
}

#[cfg(unix)]
#[test]
fn only_a_named_test_lists_the_binary() {
    use std::os::unix::fs::PermissionsExt;

    let mut fixture = Fixture::new("");
    let log = fixture.root.join("invocations.log");
    let script = fixture.root.join("logged-harness");
    let contents = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\nexec '{}' \"$@\"\n",
        fixture.program,
    );
    fs::write(&script, contents).expect("the script is written");
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755))
        .expect("the script is made executable");
    fixture.program = script;

    let take_list_and_run_counts = || {
        let contents = fs::read_to_string(&log).unwrap_or_default();
        fs::write(&log, "").expect("the log is cleared");
        let count = |arg| contents.lines().filter(|args| args.contains(arg)).count();
        (count("--list "), count("--exact "))
    };

    let passes = fixture.listed_filter("tests::passes");
    assert_eq!(
        take_list_and_run_counts(),
        (2, 0),
        "with and without --ignored"
    );
    let ignored = fixture.listed_filter("tests::is_ignored");
    take_list_and_run_counts();

    fixture.run_filter(&passes, &[]);
    assert_eq!(
        take_list_and_run_counts(),
        (0, 1),
        "a listed test is only run"
    );
    fixture.run_filter(&ignored, &[]);
    assert_eq!(
        take_list_and_run_counts(),
        (0, 0),
        "an ignored test isn't run at all"
    );
    fixture.run_named_test("tests::passes");
    assert_eq!(
        take_list_and_run_counts(),
        (2, 1),
        "a named test is listed first"
    );
}

/// Retries happen inside the single action Buck2 ran, so a flaky test is
/// reported as the pass it eventually was, unless the profile says otherwise.
#[test]
fn profiles_and_target_environments_reach_the_test() {
    let fixture = Fixture::new(
        "[profile.retried]\nretries = 2\n\
         [profile.strict]\nretries = 2\nflaky-result = 'fail'\n",
    );
    let target_env = "BUCK2_NEXTEST_TARGET_ENV=from=the=target";
    for (test_name, args, status, message) in [
        (
            "tests::flaky",
            &["-P", "retried"][..],
            "PASS",
            "flaky: passed",
        ),
        (
            "tests::flaky",
            &["-P", "strict"],
            "FAIL",
            "configured to fail when flaky",
        ),
        ("tests::flaky", &[], "FAIL", "panicked at"),
        (
            "tests::reads_target_env",
            &["--env", target_env],
            "PASS",
            "",
        ),
        ("tests::reads_target_env", &[], "FAIL", ""),
    ] {
        _ = fs::remove_file(fixture.root.join("flaky.marker"));
        let (result, code) = fixture.run_test(test_name, args);
        assert_eq!(result["status"], status, "with {args:?}: {result}");
        assert_eq!(code == 0, status == "PASS", "with {args:?}: {result}");
        assert!(
            result["message"]
                .as_str()
                .unwrap_or_default()
                .contains(message),
            "with {args:?}: {result}"
        );
    }
}

#[test]
fn paths_resolve_against_the_project_root() {
    let mut fixture = Fixture::new("[profile.chosen]\n");
    fixture.program = fixture.program.file_name().expect("a file name").into();
    let subdir = fixture.root.join("subdir");
    fs::create_dir(&subdir).expect("the subdirectory is created");
    let elsewhere = Utf8TempDir::new().expect("a temporary directory");

    for (cwd, args) in [
        (subdir.as_path(), &["list", "-P", "chosen"][..]),
        (
            elsewhere.path(),
            &[
                "list",
                "-P",
                "chosen",
                "--project-root",
                fixture.root.as_str(),
            ],
        ),
    ] {
        let listing = output(fixture.command(args).current_dir(cwd));
        assert_eq!(parse(&listing).len(), 5, "with {args:?} in {cwd}");
    }
}

#[cfg(unix)]
#[test]
fn a_setup_script_enabled_in_the_config_leaves_the_result_json_intact() {
    let fixture = Fixture::new(
        r#"
experimental = ["setup-scripts"]

[scripts.setup.noisy]
command = ["sh", "-c", "echo noise; echo BUCK2_NEXTEST_TARGET_ENV=from=the=target >> $NEXTEST_ENV"]

[[profile.default.scripts]]
filter = "all()"
setup = "noisy"
"#,
    );
    let (result, _) = fixture.run_test("tests::reads_target_env", &[]);
    assert_eq!(result["status"], "PASS", "{result}");
}

/// Nothing may be written to stdout, since Buck2 would take it as a result.
#[test]
fn errors_say_what_is_wrong_on_stderr_only() {
    const USAGE_ERROR: i32 = 2;
    let list = &["list"][..];

    let fixture = Fixture::new("");
    for (config, args, expected_code, expected) in [
        (
            "",
            &["run", "--test-name", "tests::does_not_exist"][..],
            NextestExitCode::TEST_LIST_CREATION_FAILED,
            &["no test named `tests::does_not_exist`"][..],
        ),
        (
            "",
            &["run", "--listed-test", "tests::passes"],
            USAGE_ERROR,
            &["not a filter written by `buck2-nextest list`"],
        ),
        (
            "",
            &["list", "--rustc-libdir-file", "missing.txt"],
            NextestExitCode::SETUP_ERROR,
            &["failed to read the rustc libdir", "missing.txt"],
        ),
        (
            "[[profile.default.overrides]]\nfilter = 'package(foo)'\nretries = 1\n",
            list,
            NextestExitCode::SETUP_ERROR,
            &[
                "failed to parse profile.default.overrides at index 0",
                "predicate requires a Cargo package graph",
            ],
        ),
        (
            "[[profile.default.overrides]]\nfilter = 'all()'\ntest-group = 'missing'\n",
            list,
            NextestExitCode::SETUP_ERROR,
            &["group `missing` in overrides for profile `default`"],
        ),
        (
            "experimental = ['setup-scripts']\n\
             [[profile.default.scripts]]\nfilter = 'all()'\nsetup = 'missing'\n",
            list,
            NextestExitCode::SETUP_ERROR,
            &["script `missing` specified within profile `default`"],
        ),
        (
            "experimental = ['missing']\n",
            list,
            NextestExitCode::SETUP_ERROR,
            &["unknown experimental features defined: missing"],
        ),
        (
            "[scripts.setup.unenabled]\ncommand = ['echo', 'hi']\n",
            list,
            NextestExitCode::EXPERIMENTAL_FEATURE_NOT_ENABLED,
            &["experimental features used but not enabled: setup-scripts"],
        ),
    ] {
        fixture.write_config(config);
        let output = fixture.run(args);
        let stderr = stderr(&output);
        let context = format!("{args:?} with config:\n{config}\nstderr was:\n{stderr}");

        assert!(
            output.stdout.is_empty(),
            "nothing is reported for {context}"
        );
        assert_eq!(exit_code(&output), expected_code, "for {context}");
        for message in expected {
            assert!(stderr.contains(message), "`{message}` in {context}");
        }
    }
}

/// Warnings are `tracing` events, so they arrive only because the binary
/// installs a subscriber.
#[test]
fn warnings_are_shown_on_stderr() {
    let unknown_key = "[profile.default]\nnot-a-real-key = true\n";
    let no_libdir = "failed to detect the rustc libdir";

    let fixture = Fixture::new("");
    for (config, args, warning, expected) in [
        (unknown_key, &["list"][..], "not-a-real-key", true),
        ("", &["list"], no_libdir, true),
        ("", &["list", "--no-rustc-libdir"], no_libdir, false),
    ] {
        fixture.write_config(config);
        let output = fixture.run(args);
        let stderr = stderr(&output);
        assert!(output.status.success(), "with {args:?}:\n{stderr}");
        assert_eq!(stderr.contains(warning), expected, "{args:?}:\n{stderr}");
    }
}

#[test]
fn a_configured_junit_report_is_not_written() {
    let fixture = Fixture::new("[profile.default.junit]\npath = 'junit.xml'\n");
    let (result, _) = fixture.run_test("tests::passes", &[]);

    assert_eq!(result["status"], "PASS");
    let store_dir = fixture.root.join("target");
    assert!(!store_dir.exists(), "no store directory is created");
}

#[cfg(unix)]
#[test]
fn a_dynamically_linked_test_finds_the_standard_library() {
    let fixture = Fixture::with_rustc_args("", &["-Cprefer-dynamic"]);
    let printed = output(rustc().arg("--print=target-libdir")).stdout;
    let libdir = str::from_utf8(&printed)
        .expect("the libdir is UTF-8")
        .trim_end();
    let libdir_file = fixture.root.join("rustc_libdir.txt");
    fs::write(&libdir_file, &printed).expect("the libdir file is written");
    std::os::unix::fs::symlink(libdir, fixture.root.join("libdir"))
        .expect("the libdir is linked into the project root");

    for libdir_args in [
        ["--rustc-libdir", libdir],
        ["--rustc-libdir", "libdir"],
        ["--rustc-libdir-file", libdir_file.as_str()],
        ["--rustc-libdir-file", "rustc_libdir.txt"],
    ] {
        let mut command = fixture.command(&["run", "--test-name", "tests::passes"]);
        command.args(libdir_args);
        // Cargo and nextest put the libdir on these when running this test,
        // which would hide a missing one.
        for name in [
            "LD_LIBRARY_PATH",
            "DYLD_LIBRARY_PATH",
            "DYLD_FALLBACK_LIBRARY_PATH",
        ] {
            command.env_remove(name);
        }
        let output = output(&mut command);
        let (result, _) = single_result(&output);
        assert_eq!(result["status"], "PASS", "with {libdir_args:?}: {result}");
        assert!(!stderr(&output).contains("failed to detect the rustc libdir"));
    }
}
