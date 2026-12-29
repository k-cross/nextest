// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Loading nextest configuration with experimental features enabled from both
//! the environment and configuration files.

use camino::Utf8Path;
use nextest_filtering::ParseContext;
use nextest_runner::{
    config::core::{
        ConfigExperimental, ConfigFileSelection, ConfigPaths, DefaultConfigWarnings, NextestConfig,
        ToolConfigFile, VersionOnlyConfig,
    },
    errors::ConfigParseError,
};

/// Loads [`NextestConfig`] from `.config/nextest.toml` under `workspace_root`
/// (or an explicit `config_file`), honouring experimental features enabled in
/// both the configuration file and the environment.
///
/// Frontends that evaluate `nextest-version` constraints between reading
/// [`VersionOnlyConfig`] and parsing the full configuration can call
/// [`VersionOnlyConfig::from_sources`] and [`NextestConfig::from_sources`]
/// directly instead.
pub fn load_config(
    workspace_root: &Utf8Path,
    pcx: &ParseContext<'_>,
    config_file: Option<&Utf8Path>,
    tool_config_files: &[ToolConfigFile],
) -> Result<NextestConfig, ConfigParseError> {
    let selection = ConfigFileSelection::new(config_file);
    let paths = ConfigPaths::capture(workspace_root).map_err(|error| {
        ConfigParseError::from_paths_capture_error(workspace_root, config_file, error)
    })?;
    let version_only_config =
        VersionOnlyConfig::from_sources_with_paths(&paths, selection, tool_config_files)?;
    let from_config = version_only_config.experimental();
    if let Some(error) = from_config.source_errors().next() {
        return Err(error);
    }

    let mut experimental = ConfigExperimental::from_env();
    experimental.extend(from_config.known());

    NextestConfig::from_sources_with_paths(
        &paths,
        pcx,
        selection,
        tool_config_files,
        &experimental,
        &mut DefaultConfigWarnings::default(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use camino_tempfile::Utf8TempDir;
    use nextest_runner::errors::ConfigParseErrorKind;

    fn write_repo_config(dir: &Utf8TempDir, contents: &str) {
        let config_dir = dir.path().join(".config");
        std::fs::create_dir_all(&config_dir).expect("created .config");
        std::fs::write(config_dir.join("nextest.toml"), contents).expect("wrote nextest.toml");
    }

    #[test]
    fn load_config_honours_experimental_features_in_file() {
        let dir = Utf8TempDir::new().expect("created temp dir");
        write_repo_config(
            &dir,
            r#"
experimental = ["setup-scripts"]

[scripts.setup.prepare]
command = ["echo", "ok"]
"#,
        );

        let pcx = ParseContext::without_graph();
        load_config(dir.path(), &pcx, None, &[])
            .expect("setup-scripts enabled in the file allows [scripts.setup]");
    }

    #[test]
    fn load_config_rejects_unknown_experimental_features() {
        let dir = Utf8TempDir::new().expect("created temp dir");
        write_repo_config(&dir, "experimental = [\"not-a-real-feature\"]\n");

        let pcx = ParseContext::without_graph();
        let error = load_config(dir.path(), &pcx, None, &[])
            .expect_err("unknown experimental feature is rejected");
        assert!(
            matches!(
                error.kind(),
                ConfigParseErrorKind::UnknownExperimentalFeatures { .. }
            ),
            "expected UnknownExperimentalFeatures, got {:?}",
            error.kind()
        );
    }
}
