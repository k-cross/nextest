// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Converting a Buck2 test target into nextest's types.
//!
//! Nextest models a test suite as a binary belonging to a package, which is a
//! Cargo shape. Buck2's equivalent is a configured target label, so the target
//! becomes both a [`RustTestBinary`] and the [`PackageInfo`] it refers to.
//!
//! Buck2's internal runner works one target at a time -- each action it runs
//! covers a single test binary -- so unlike a whole-run integration, there is
//! exactly one of each to build here.

use crate::errors::Result;
use camino::{Utf8Path, Utf8PathBuf};
use iddqd::IdOrdMap;
use nextest_session::{
    BinaryList, BinaryListState, BuildPlatform, BuildPlatforms, PackageId, PackageInfo,
    PlatformLibdir, RustBinaryId, RustBuildMeta, RustTestBinary, RustTestBinaryKind,
    TestBinaryInvocation,
};
use semver::Version;
use std::{collections::BTreeMap, sync::Arc};

/// The one test target this invocation is about, as the rule described it.
#[derive(Debug)]
pub(crate) struct TargetInput<'a> {
    /// The target's label, e.g. `root//app/tests:zebra`.
    pub(crate) label: &'a str,

    /// The test binary to run.
    pub(crate) program: Utf8PathBuf,

    /// Arguments that belong before nextest's own, from the harness command.
    pub(crate) leading_args: Vec<String>,

    /// The target's own environment, applied to the test process.
    pub(crate) env: BTreeMap<String, String>,

    /// The directory Buck2 ran this action in, which is where the test runs.
    pub(crate) cwd: Utf8PathBuf,

    /// The libdir of the toolchain that built the binary, if the rule gave one.
    pub(crate) rustc_libdir: Option<PlatformLibdir>,
}

/// A [`BinaryList`] plus the package its binary refers to.
///
/// The two travel together because `RustTestArtifact::from_binary_list` looks
/// packages up by ID, and the map must outlive the resulting `TestList`.
#[derive(Debug)]
pub(crate) struct Buck2BinaryList {
    /// The binary to list or run.
    pub(crate) binary_list: Arc<BinaryList>,

    /// The package the binary belongs to, keyed by the target label.
    pub(crate) packages: IdOrdMap<PackageInfo>,
}

/// Converts a Buck2 target into a single-binary list.
///
/// `project_root` is the directory a relative program path resolves against.
pub(crate) fn to_binary_list(
    input: TargetInput<'_>,
    project_root: &Utf8Path,
) -> Result<Buck2BinaryList> {
    let mut build_platforms = BuildPlatforms::new_with_no_target()?;
    if let Some(libdir) = input.rustc_libdir {
        build_platforms.host.libdir = libdir;
    }

    let name = target_name(input.label).to_owned();
    let package_id = PackageId::new(input.label.to_owned());

    let binary = RustTestBinary {
        id: RustBinaryId::new(input.label),
        path: resolve_path(project_root, input.program),
        package_id: input.label.to_owned(),
        kind: RustTestBinaryKind::TEST,
        name: name.clone(),
        build_platform: BuildPlatform::Target,
        invocation: TestBinaryInvocation {
            leading_args: input.leading_args,
            env: input.env,
        },
    };

    let mut packages = IdOrdMap::new();
    packages.insert_overwrite(PackageInfo::new(
        package_id,
        name,
        Version::new(0, 0, 0),
        input.cwd,
    ));

    let rust_build_meta: RustBuildMeta<BinaryListState> =
        RustBuildMeta::new(project_root, project_root, build_platforms);

    Ok(Buck2BinaryList {
        binary_list: Arc::new(BinaryList {
            rust_build_meta,
            rust_binaries: vec![binary],
        }),
        packages,
    })
}

/// Returns the bare target name from a label.
///
/// A Buck2 label is `cell//package:name`, so the name is whatever follows the
/// last colon. A label without one is not something Buck2 produces; treating
/// the whole string as the name keeps this total rather than fallible, since
/// nothing downstream is harmed by a name that is merely unusual.
fn target_name(label: &str) -> &str {
    match label.rsplit_once(':') {
        Some((_, name)) => name,
        None => label,
    }
}

/// Resolves a possibly-relative path from Buck2 against the project root.
pub(crate) fn resolve_path(project_root: &Utf8Path, path: Utf8PathBuf) -> Utf8PathBuf {
    if path.is_absolute() {
        path
    } else {
        project_root.join(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(label: &str, program: &str) -> Buck2BinaryList {
        to_binary_list(
            TargetInput {
                label,
                program: Utf8PathBuf::from(program),
                leading_args: vec!["--flag".to_owned()],
                env: BTreeMap::from([("ZEBRA".to_owned(), "stripes".to_owned())]),
                cwd: Utf8PathBuf::from("/project"),
                rustc_libdir: None,
            },
            Utf8Path::new("/project"),
        )
        .expect("conversion succeeds")
    }

    #[test]
    fn the_label_becomes_the_binary_id_and_package_id() {
        let converted = convert("root//app/tests:zebra", "buck-out/gen/zebra");
        let binary = &converted.binary_list.rust_binaries[0];

        assert_eq!(binary.id.as_str(), "root//app/tests:zebra");
        assert_eq!(binary.package_id, "root//app/tests:zebra");
        assert_eq!(binary.name, "zebra");
        assert_eq!(binary.kind, RustTestBinaryKind::TEST);
    }

    #[test]
    fn relative_programs_resolve_against_the_project_root() {
        let converted = convert("root//app/tests:zebra", "buck-out/gen/zebra");
        assert_eq!(
            converted.binary_list.rust_binaries[0].path,
            "/project/buck-out/gen/zebra"
        );
    }

    #[test]
    fn absolute_programs_are_left_alone() {
        let converted = convert("root//app:aardvark", "/abs/path/aardvark");
        assert_eq!(
            converted.binary_list.rust_binaries[0].path,
            "/abs/path/aardvark"
        );
    }

    /// A test runs where Buck2 ran the action, not in its package directory:
    /// the paths Buck2 hands it are relative to the project root.
    #[test]
    fn cwd_is_where_buck2_ran_the_action() {
        let converted = convert("root//app/tests:zebra", "buck-out/gen/zebra");
        let binary = &converted.binary_list.rust_binaries[0];
        assert_eq!(binary.invocation.leading_args, vec!["--flag"]);
        assert_eq!(
            binary.invocation.env.get("ZEBRA").map(String::as_str),
            Some("stripes"),
            "the target's environment reaches the invocation"
        );

        let package_id = PackageId::new("root//app/tests:zebra".to_owned());
        let package = converted.packages.get(&package_id).expect("present");
        assert_eq!(package.manifest_dir, "/project");
    }

    /// Building the test list looks the package up by the binary's package ID,
    /// so a mismatch here fails the run rather than producing a bad listing.
    #[test]
    fn the_binary_has_a_matching_package() {
        let converted = convert("root//app:aardvark", "out/aardvark");
        let binary = &converted.binary_list.rust_binaries[0];
        let package_id = PackageId::new(binary.package_id.clone());
        let package = converted.packages.get(&package_id).expect("present");
        assert_eq!(package.name, binary.name);
    }

    #[test]
    fn a_label_without_a_colon_is_its_own_name() {
        assert_eq!(target_name("root//app:aardvark"), "aardvark");
        assert_eq!(target_name("root//:demo"), "demo");
        assert_eq!(target_name("weird"), "weird");
    }
}
