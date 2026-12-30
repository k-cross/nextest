// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Working out where the Buck2 project root is.
//!
//! This is the directory `.config/nextest.toml` is looked up under, and the
//! `NEXTEST_WORKSPACE_ROOT` tests see. Buck2 usually runs each action from the
//! project root, but a rule can turn `run_from_project_root` off.

use crate::errors::{ExpectedError, Result};
use camino::{Utf8Path, Utf8PathBuf};

/// Finds the project root by walking up from `start`.
///
/// The nearest `.buckroot` wins outright. Failing that, the outermost
/// `.buckconfig` does: cells nest, and the project encloses all of them.
fn find_project_root(start: &Utf8Path) -> Option<&Utf8Path> {
    let marked = |file| {
        let ancestors = start.ancestors();
        ancestors.filter(move |dir: &&Utf8Path| dir.join(file).exists())
    };
    marked(".buckroot")
        .next()
        .or_else(|| marked(".buckconfig").last())
}

/// Settles on an absolute project root for this invocation.
///
/// Symlinks in an explicit `--project-root` are deliberately not resolved, so
/// that tests see the path that was given.
pub(crate) fn resolve(explicit: Option<&Utf8Path>, cwd: &Utf8Path) -> Result<Utf8PathBuf> {
    match explicit {
        Some(path) => {
            camino::absolute_utf8(path).map_err(|error| ExpectedError::ProjectRootAbsolute {
                path: path.to_owned(),
                error,
            })
        }
        None => Ok(find_project_root(cwd).unwrap_or(cwd).to_owned()),
    }
}

/// Returns the directory Buck2 ran this action in, as a UTF-8 absolute path.
pub(crate) fn current_dir() -> Result<Utf8PathBuf> {
    camino::absolute_utf8(".").map_err(ExpectedError::CurrentDir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino_tempfile::Utf8TempDir;
    use std::fs;

    #[test]
    fn markers_identify_the_project_root() {
        for (markers, expected) in [
            (&["project/.buckroot", "project/cell/.buckconfig"][..], true),
            (&["project/.buckconfig", "project/cell/.buckconfig"], true),
            (&[], false),
        ] {
            let temp = Utf8TempDir::new().expect("a temporary directory");
            let output = temp.path().join("project/cell/buck-out/isolation");
            fs::create_dir_all(&output).expect("the directory is created");
            for marker in markers {
                fs::write(temp.path().join(marker), "").expect("the marker file is written");
            }

            let root = temp.path().join("project");
            assert_eq!(
                find_project_root(&output),
                expected.then_some(root.as_path()),
                "with {markers:?}"
            );
        }
    }

    #[test]
    fn a_relative_root_is_made_absolute() {
        let root = resolve(Some(".".into()), "/unused".into()).expect("`.` is made absolute");
        assert!(root.is_absolute(), "got {root}");
    }
}
