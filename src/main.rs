#![allow(dead_code)]

mod cli;
mod config;
mod soil;
mod adapter;
mod db;
mod audit;
mod fence;
mod lock;
mod snapshot;

use clap::Parser;
use cli::Cli;

fn main() {
    let cli = Cli::parse();
    if let Err(e) = cli::run(cli) {
        eprintln!("error: {e}");
        std::process::exit(1);
    }
}
