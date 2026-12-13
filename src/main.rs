//! Checks a repository's written rules without compiling anything.

use std::process::ExitCode;

use clap::Parser;

#[derive(Parser)]
#[command(name = "repo-rules", version, about)]
struct Cli {}

fn main() -> ExitCode {
    let Cli {} = Cli::parse();
    ExitCode::SUCCESS
}
