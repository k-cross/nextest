// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Loading nextest configuration with experimental features enabled from both
//! the environment and configuration files.

use camino::Utf8Path;
use nextest_filtering::ParseContext;
use nextest_runner::{
    config::core::{ConfigExperimental, NextestConfig, ToolConfigFile, VersionOnlyConfig},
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
    let version_only_config =
        VersionOnlyConfig::from_sources(workspace_root, config_file, tool_config_files)?;
    let from_config = version_only_config.experimental();
    if let Some(error) = from_config.source_errors().next() {
        return Err(error);
    }

    let mut experimental = ConfigExperimental::from_env();
    experimental.extend(from_config.known());

    NextestConfig::from_sources(
        workspace_root,
        pcx,
        config_file,
        tool_config_files,
        &experimental,
    )
}
