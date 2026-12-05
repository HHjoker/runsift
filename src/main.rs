use std::process;

use anyhow::Result;
use clap::Parser;

use runsift::cli::{Cli, Command};
use runsift::{ai, capture, card, cite, compare, importer, inspect, mcp, query};

fn main() {
    match try_main() {
        Ok(code) => process::exit(code),
        Err(error) => {
            // 70 (EX_SOFTWARE) marks a RunSift failure and can never collide
            // with a status the wrapped command produced.
            eprintln!("runsift: {error:#}");
            process::exit(70);
        }
    }
}

fn try_main() -> Result<i32> {
    let cli = Cli::parse();

    match cli.command {
        Command::Run(args) => capture::run(args),
        Command::Import(args) => importer::run(args),
        Command::Inspect(args) => inspect::run(args),
        Command::Investigate(args) => runsift::investigate::run(args),
        Command::Context(args) => ai::context_command(args),
        Command::Analyze(args) => ai::analyze_command(args),
        Command::Cite(args) => cite::command(args),
        Command::Mcp(args) => mcp::run(args),
        Command::Query(args) => query::run(args),
        Command::Card(args) => card::run(args),
        Command::Compare(args) => compare::run(args),
    }
}
