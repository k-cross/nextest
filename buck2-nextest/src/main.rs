// Copyright (c) The nextest Contributors
// SPDX-License-Identifier: MIT OR Apache-2.0

use buck2_nextest::App;
use clap::Parser;
use std::{
    env,
    io::{self, BufWriter},
    process::ExitCode,
};
use tracing_subscriber::{
    Layer,
    filter::{LevelFilter, Targets},
    layer::SubscriberExt,
    util::SubscriberInitExt,
};

/// Sends nextest's warnings to stderr.
///
/// Without a subscriber every `tracing` warning nextest raises is discarded,
/// so an ignored configuration key or an undetectable rustc libdir would be
/// dropped silently. Buck2 reads this process's stdout for the result JSON,
/// so the logs go to stderr, which Buck2 shows with the test's own output.
fn init_logging() {
    let default_targets = || Targets::new().with_default(LevelFilter::INFO);
    let targets = match env::var("NEXTEST_LOG") {
        Ok(filter) if !filter.is_empty() => filter.parse::<Targets>().unwrap_or_else(|error| {
            eprintln!("ignoring NEXTEST_LOG, which could not be parsed: {error}");
            default_targets()
        }),
        _ => default_targets(),
    };

    tracing_subscriber::registry()
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(io::stderr)
                .without_time()
                .with_target(false)
                .with_filter(targets),
        )
        .init();
}

fn main() -> ExitCode {
    init_logging();
    let cli_args: Vec<String> = env::args_os()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let app = App::parse_from(&cli_args);

    let mut writer = BufWriter::new(io::stdout());

    let code = match app.exec(&mut writer, cli_args) {
        Ok(code) => code,
        Err(error) => {
            let code = error.exit_code();
            eprint!("{}", error.render());
            code
        }
    };
    ExitCode::from(code as u8)
}
