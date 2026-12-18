//! Portable runner for the same maintenance commands exposed by diag-cli.
#![forbid(unsafe_code)]

use clap::Parser;
use std::{io, process::ExitCode};

#[derive(Parser)]
#[command(version)]
enum Cli {
    #[command(subcommand)]
    Rules(rules_cli::Command),
}

fn main() -> ExitCode {
    let Cli::Rules(command) = Cli::parse();
    match command.run(&mut io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("Rules={e}");
            ExitCode::FAILURE
        }
    }
}
