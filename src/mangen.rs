// Generate man pages for petal and all subcommands.
//
// Usage:
//   cargo run --bin petal-mangen -- <output-dir>
//
// This produces:
//   petal.1              — main man page
//   petal-install.1      — petal install subcommand
//   petal-fence.1        — petal fence subcommand
//   petal-fence-install.1 — petal fence install subcommand
//   etc.
//
// Install to system:
//   sudo cp target/man/*.1 /usr/share/man/man1/
//   sudo mandb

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

use clap::CommandFactory;
use std::path::PathBuf;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out_dir = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/man"));

    std::fs::create_dir_all(&out_dir)?;

    let cmd = cli::Cli::command();
    generate_recursive(&cmd, &[], &out_dir)?;

    println!("man pages written to {}", out_dir.display());
    println!("install with: sudo cp {}/*.1 /usr/share/man/man1/ && sudo mandb", out_dir.display());
    Ok(())
}

/// Recursively generate man pages for a command and all its subcommands.
/// `parents` tracks the command chain, e.g. [] for top-level, ["fence"] for petal fence.
fn generate_recursive(
    cmd: &clap::Command,
    parents: &[&str],
    out_dir: &std::path::Path,
) -> Result<(), Box<dyn std::error::Error>> {
    // Build the display name: "petal", "petal fence", "petal fence install"
    let mut display_parts = vec!["petal"];
    display_parts.extend_from_slice(parents);
    let display_name = display_parts.join(" ");

    // Build the file name: "petal", "petal-fence", "petal-fence-install"
    let file_name = display_parts.join("-");

    // Set the command name to the display form.
    let leaked: &'static str = Box::leak(display_name.clone().into_boxed_str());
    let named_cmd = cmd.clone().name(leaked);

    let man = clap_mangen::Man::new(named_cmd);
    let mut buf = Vec::new();
    man.render(&mut buf)?;

    // Fix any nested subcommand references: clap_mangen joins with "\-"
    // (escaped hyphen), replace all occurrences so "petal fence\-install"
    // becomes "petal fence install".
    let content = String::from_utf8(buf)?;
    let fixed = content.replace("\\-", " ");
    std::fs::write(out_dir.join(format!("{file_name}.1")), fixed.as_bytes())?;

    // Recurse into subcommands.
    for sub in cmd.get_subcommands() {
        if sub.get_name() == "help" { continue; }
        let mut child_parents = parents.to_vec();
        child_parents.push(sub.get_name());
        generate_recursive(sub, &child_parents, out_dir)?;
    }

    Ok(())
}
