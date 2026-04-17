use clap::Args as ClapArgs;
use crate::lock;

#[derive(ClapArgs)]
pub struct Args {
    /// Package to pin, e.g. firefox@107.0 (omit for export/import)
    pub package: Option<String>,
    /// Unpin a package
    #[arg(long)]
    pub unlock: bool,
    /// Export full environment snapshot
    #[arg(long)]
    pub export: bool,
    /// Import and restore an environment snapshot
    #[arg(long)]
    pub import: Option<String>,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    // Export environment.
    if args.export {
        let json = lock::export_env()?;
        println!("{json}");
        return Ok(());
    }

    // Import environment.
    if let Some(ref path) = args.import {
        let actions = lock::import_env(path)?;
        if actions.is_empty() {
            println!("environment matches — nothing to do");
        } else {
            println!("to restore this environment, run:\n");
            for action in &actions {
                println!("  {action}");
            }
            println!("\n{} action(s) needed", actions.len());
        }
        return Ok(());
    }

    // Pin or unpin.
    match (&args.package, args.unlock) {
        (Some(pkg), true) => {
            lock::unpin(pkg)?;
            println!("unpinned '{pkg}'");
        }
        (Some(spec), false) => {
            if !spec.contains('@') {
                return Err(format!(
                    "pin format: package@version (got '{spec}')\n  example: petal lock firefox@134.0"
                ).into());
            }
            lock::pin(spec)?;
            let (pkg, ver) = spec.split_once('@').unwrap();
            println!("pinned '{pkg}' at version {ver}");
        }
        (None, _) => {
            // No package specified — show current pins.
            let lockfile = lock::load();
            if lockfile.pins.is_empty() {
                println!("no pinned packages");
                println!("\nusage:");
                println!("  petal lock <pkg@version>   pin a package");
                println!("  petal lock --unlock <pkg>  remove a pin");
                println!("  petal lock --export        export environment to JSON");
                println!("  petal lock --import <file> import environment from JSON");
            } else {
                println!("{:<30} {:<15} {}",
                    "PACKAGE", "VERSION", "SOIL");
                println!("{}", "─".repeat(60));
                for p in &lockfile.pins {
                    println!("{:<30} {:<15} {}",
                        p.package, p.version,
                        p.soil.as_deref().unwrap_or("*"));
                }
                println!("\n{} pin(s)", lockfile.pins.len());
            }
        }
    }
    Ok(())
}
