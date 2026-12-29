# Copyright (c) The nextest Contributors
# SPDX-License-Identifier: MIT OR Apache-2.0

"""A `rust_test` whose tests Buck2 runs one at a time, through nextest.

The stock `rust_test` surfaces a whole libtest binary as a single unit of work:
ten `#[test]` functions are one row in `buck2 test`, and one cache entry. This
rule compiles the very same harness -- it reuses the prelude rule's attributes
and implementation -- but returns `InternalRunnerTestInfo` in place of
`ExternalRunnerTestInfo`, which asks Buck2 to

1. run `buck2-nextest list` to discover the binary's tests,
2. run `buck2-nextest run ... --listed-test <filter>` once per discovered test, and
3. read each command's JSON through the callbacks below.

Buck2 keeps everything that spans tests: scheduling, concurrency, caching, and
the results UI. Nextest keeps everything within a test, because `run` drives
the real nextest pipeline -- the profile's retries, slow-test handling, leak
detection, and the environment a test sees. The target's own `env` is part of
that last one: it is handed to `buck2-nextest` as `--env` rather than set on the
action, so it lands on the test process and cannot reconfigure the runner.

The callbacks are pure Starlark and cannot run anything, so all the judgement
lives in `buck2-nextest` and they are left as `json.decode`.

Swapping the provider is what makes this opt-in per target. Buck2 checks for
`InternalRunnerTestInfo` before `ExternalRunnerTestInfo`, so a target built by
this rule never reaches an external test runner, and every other target is
untouched.
"""

load("@prelude//rust:rust_binary.bzl", _prelude_rust_test = "rust_test")
load("@prelude//rust:rust_toolchain.bzl", "RustToolchainInfo")
load(":nextest_toolchain.bzl", "NextestToolchainInfo")

def _parse_test_listing(listing_content: str) -> list[dict[str, str]]:
    # `buck2-nextest list` writes a JSON array of {"name", "filter"}, plus
    # {"status", "message"} on ignored tests. A target without tests is still
    # `[]`, so empty output is an error rather than an empty listing.
    return json.decode(listing_content)

def _parse_test_result(stdout: str, stderr: str, exit_code: int) -> list[dict]:
    _ = stderr  # @unused -- nextest's own reporter writes here, for the log.
    _ = exit_code  # @unused -- the status is in the JSON; see below.

    # Returning nothing asks Buck2 to synthesize a pass or failure from the exit
    # code, which is the right answer when the run did not get far enough to say
    # anything. `buck2-nextest` keeps its exit code consistent with this JSON so
    # that the two agree either way.
    if not stdout.strip():
        return []
    return json.decode(stdout)

def _rustc_libdir_args(ctx: AnalysisContext) -> list[typing.Any]:
    """Names the standard library directory of the toolchain that built the test."""
    toolchain = ctx.attrs._rust_toolchain[RustToolchainInfo]
    triple = toolchain.rustc_target_triple

    # Buck2 links and locates an explicit standard library like any other
    # dependency, so there is no directory to add.
    if toolchain.explicit_sysroot_deps != None:
        return ["--no-rustc-libdir"]

    if toolchain.sysroot_path != None and triple != None:
        libdir = "lib/rustlib/{}/lib".format(triple)
        return ["--rustc-libdir", toolchain.sysroot_path.project(libdir)]

    command = cmd_args(toolchain.compiler)
    env = dict(toolchain.rustc_env)
    if toolchain.sysroot_path != None:
        command.add(cmd_args(toolchain.sysroot_path, format = "--sysroot={}"))
    if triple != None:
        command.add("--target={}".format(triple))
    if toolchain.rust_target_path != None:
        command.add("-Zunstable-options")
        env["RUSTC_BOOTSTRAP"] = "1"
        env["RUST_TARGET_PATH"] = toolchain.rust_target_path[DefaultInfo].default_outputs[0]

    libdir_file = ctx.actions.declare_output("rustc_libdir.txt")
    command.add(cmd_args(libdir_file.as_output(), format = "--print=target-libdir={}"))
    ctx.actions.run(command, category = "nextest_rustc_libdir", env = env)
    return ["--rustc-libdir-file", libdir_file]

def _nextest_test_impl(ctx: AnalysisContext) -> list[Provider]:
    # Everything the prelude rule produces is kept except the provider that
    # would route this to an external runner, so `buck2 run`, the default
    # outputs, and rust-analyzer discovery all behave as they would for a plain
    # `rust_test`.
    providers = []
    external = None
    for provider in _prelude_rust_test.impl(ctx):
        if isinstance(provider, ExternalRunnerTestInfo):
            external = provider
        else:
            providers.append(provider)

    if external == None:
        fail("the prelude rust_test rule returned no ExternalRunnerTestInfo")

    toolchain = ctx.attrs._nextest_toolchain[NextestToolchainInfo]

    # The harness command is the test binary followed by whatever arguments the
    # prelude decided it needs. The binary stays an argument rather than being
    # turned into a string, so Buck2 keeps it as an input and materializes it.
    harness = list(external.command)
    common = [
        "--label",
        str(ctx.label.raw_target()),
        "--program",
        harness[0],
    ]
    for arg in harness[1:]:
        common += ["--arg", arg]

    # The target's environment is passed to `buck2-nextest` as data rather than
    # set on the action, so it reaches the test process and nothing else. Set on
    # the action it would also be the environment `buck2-nextest` itself reads,
    # where a target's `NEXTEST_PROFILE` or `NEXTEST_LOG` would reconfigure the
    # runner instead of describing what its test needs.
    for name, value in external.env.items():
        common += ["--env", cmd_args(name, value, delimiter = "=")]

    if toolchain.profile != None:
        common += ["--profile", toolchain.profile]
    if toolchain.config_file != None:
        common += ["--config-file", toolchain.config_file]
    common += _rustc_libdir_args(ctx)

    providers.append(InternalRunnerTestInfo(
        # Carried through so that `[test] use_internal_runner = rust` still
        # selects on the framework this target actually is. The constructor
        # spells this `type`, while the field it sets reads back as `test_type`.
        type = external.test_type,
        listing_command = [toolchain.nextest, "list"] + common,
        # Buck2 appends the chosen test's `filter` as the final argument, so
        # this ends with a bare `--listed-test` for that value to bind to.
        command = [toolchain.nextest, "run"] + common + ["--listed-test"],
        parse_test_listing = _parse_test_listing,
        parse_test_result = _parse_test_result,
        # Passed above as `--env` instead, so the target's environment applies
        # to the test process rather than to `buck2-nextest`.
        env = {},
        # Passed through so `buck2 test --include` and `--exclude` keep working.
        labels = external.labels,
        contacts = external.contacts,
        run_from_project_root = external.run_from_project_root,
        use_project_relative_paths = external.use_project_relative_paths,
        default_executor = external.default_executor,
        executor_overrides = external.executor_overrides,
        local_resources = external.local_resources,
        required_local_resources = external.required_local_resources,
        worker = external.worker,
    ))

    return providers

nextest_test = rule(
    impl = _nextest_test_impl,
    attrs = _prelude_rust_test.attrs | {
        "_nextest_toolchain": attrs.toolchain_dep(
            default = "toolchains//:nextest",
            providers = [NextestToolchainInfo],
        ),
    },
    uses_plugins = _prelude_rust_test.uses_plugins,
    supports_incoming_transition = _prelude_rust_test.supports_incoming_transition,
    doc = "A rust_test whose tests Buck2 discovers and runs one at a time, through nextest.",
)
