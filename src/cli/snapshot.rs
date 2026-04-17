use clap::{Args as ClapArgs, Subcommand};
use crate::snapshot;

#[derive(ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub command: SnapshotCommands,
}

#[derive(Subcommand)]
pub enum SnapshotCommands {
    /// Create a named system snapshot
    Create { name: Option<String> },
    /// List all snapshots
    List,
    /// Roll the system back to a snapshot
    Restore { name: String },
    /// Delete a snapshot
    Rm { name: String },
    /// Show what changed between a snapshot and now
    Diff { name: String },
    /// Toggle automatic pre-operation snapshots
    Auto { state: String },
    /// Delete old auto-snapshots, keeping the N most recent
    Prune {
        #[arg(long, default_value = "10")]
        keep: usize,
    },
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        SnapshotCommands::Create { name } => {
            let meta = snapshot::create(name.as_deref(), "manual", "user-created")?;
            println!("created snapshot '{}' ({})", meta.name, meta.backend);
            println!("  path: {}", meta.path);
        }

        SnapshotCommands::List => {
            let snaps = snapshot::list_snapshots()?;
            if snaps.is_empty() {
                println!("no snapshots");
                return Ok(());
            }
            println!("{:<40} {:<8} {:<8} {}",
                "NAME", "BACKEND", "TRIGGER", "TIMESTAMP");
            println!("{}", "─".repeat(80));
            for s in &snaps {
                println!("{:<40} {:<8} {:<8} {}",
                    s.name, s.backend, s.trigger, s.timestamp);
            }
            println!("\n{} snapshot(s)", snaps.len());
        }

        SnapshotCommands::Restore { name } => {
            println!("restoring snapshot '{name}' ...");
            snapshot::restore(&name)?;
        }

        SnapshotCommands::Rm { name } => {
            snapshot::remove(&name)?;
            println!("removed snapshot '{name}'");
        }

        SnapshotCommands::Diff { name } => {
            let changes = snapshot::diff(&name)?;
            for line in &changes {
                println!("{line}");
            }
        }

        SnapshotCommands::Auto { state } => {
            let enabled = match state.as_str() {
                "on" | "true" | "1" | "yes" => true,
                "off" | "false" | "0" | "no" => false,
                _ => return Err(format!("invalid state '{}' — use on/off", state).into()),
            };
            snapshot::set_auto(enabled)?;
            println!("auto-snapshots {}", if enabled { "enabled" } else { "disabled" });
        }

        SnapshotCommands::Prune { keep } => {
            let removed = snapshot::prune(keep)?;
            println!("pruned {removed} auto-snapshot(s), keeping {keep} most recent");
        }
    }
    Ok(())
}
