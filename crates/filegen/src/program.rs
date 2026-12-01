//! The `filegen` command: reads the command line and runs it. The
//! binary's `main.rs` only calls [`main`], so one binary that holds
//! several programs (#361) can call it too.

use std::process::exit;

use crate::cli::{Cli, Command, RunArgs};
use crate::run::{opts_from_args, run, Outcome, RunError};
use clap::Parser;

pub fn main() {
    let cli = Cli::parse();
    match cli.command {
        Command::Run(args) => exit(run_command(args)),
    }
}

/// Runs `filegen run`; returns the exit code.
fn run_command(args: RunArgs) -> i32 {
    let opts = match opts_from_args(args) {
        Ok(opts) => opts,
        Err(msg) => {
            eprintln!("{msg}");
            return 2;
        }
    };
    match run(opts) {
        Ok(Outcome::Ok) => 0,
        Ok(Outcome::Failed(msg)) => {
            eprintln!("filegen: failed: {msg}");
            1
        }
        Ok(Outcome::Interrupted(sig)) => 128 + sig,
        Err(e) => {
            eprintln!("filegen: {e}");
            match e {
                RunError::Usage(_) | RunError::Config(_) | RunError::State { .. } => 2,
                RunError::Io(_) => 1,
            }
        }
    }
}
