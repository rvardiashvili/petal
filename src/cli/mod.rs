use clap::{Parser, Subcommand};

mod audit;
mod install;
mod remove;
mod upgrade;
mod refresh;
mod seed;
mod info;
mod list;
mod stem;
mod soil;
mod fence;
mod garden;
mod lock;
mod snapshot;
mod sync;
mod verify;

#[derive(Parser)]
#[command(name = "petal", about = "Distro-agnostic package manager layer")]
#[command(version, propagate_version = true)]
#[command(disable_version_flag = true)]
pub struct Cli {
    /// Print version and exit
    #[arg(short = 'v', short_alias = 'V', long = "version", global = true, action = clap::ArgAction::Version)]
    pub version: (),

    #[command(subcommand)]
    pub command: Commands,
}

#[derive(Subcommand)]
pub enum Commands {
    /// Install a package from the best available soil
    Install(install::Args),
    /// Remove an installed package
    Remove(remove::Args),
    /// Upgrade packages (refreshes PM databases first)
    Upgrade(upgrade::Args),
    /// Refresh package databases without upgrading (pacman -Sy, apt update, …)
    Refresh(refresh::Args),
    /// Search for a package across all soils
    Seed(seed::Args),
    /// Show info about an installed package
    Info(info::Args),
    /// List installed plants (filter by soil or explicit-only)
    List(list::Args),
    /// Pass commands directly to a soil's package manager
    Stem(stem::Args),
    /// Manage soils (enable, disable, list, snapshot, rollback)
    Soil(soil::Args),
    /// Manage fenced (isolated) applications
    Fence(fence::Args),
    /// Live dashboard of installed packages and soils
    Garden,
    /// Pin packages to specific versions (lockfile management)
    Lock(lock::Args),
    /// Create and restore full system snapshots
    Snapshot(snapshot::Args),
    /// Search and filter the audit log
    Audit(audit::Args),
    /// Verify integrity of installed packages
    Verify(verify::Args),
    /// Import installed packages into Petal's database
    Sync(sync::Args),
}

/// Ensure all files petal needs exist before running any command:
///   1. Adapter scripts for ALL known managers (not just detected ones — container
///      soils need their adapter even when the PM isn't installed natively).
///   2. User petal.toml if absent.
///   3. Soil definition .toml files for every detected native PM → user soils dir.
///   4. Container soil template .toml files → user soils examples dir (not active
///      until the user copies them up and adds them to petal.toml).
fn bootstrap() {
    use crate::soil::{detect_all, CONTAINER_TEMPLATES};
    use crate::adapter::scripts;
    use crate::config::{
        user_config_path, user_soils_dir, user_soils_examples_dir,
        save_user_config, generate_default_config,
    };

    // 1. Generate adapter scripts for every known manager.
    scripts::ensure_all_known();

    // 2. Write user petal.toml if it doesn't exist yet.
    if !user_config_path().exists() {
        if let Err(e) = save_user_config(&generate_default_config()) {
            eprintln!("warning: could not write user config: {e}");
        }
    }

    let detected = detect_all();

    // 3. Write soil definition files for detected native PMs → user soils dir.
    let soils_dir = user_soils_dir();
    if std::fs::create_dir_all(&soils_dir).is_ok() {
        for pm in &detected {
            let path = soils_dir.join(format!("{}.toml", pm.soil_name()));
            if path.exists() { continue; }
            let def = pm.to_soil_def();
            match toml::to_string_pretty(&def) {
                Ok(content) => { let _ = std::fs::write(&path, content); }
                Err(e) => eprintln!("warning: serialising {}: {e}", pm.soil_name()),
            }
        }
    }

    // 4. Write container soil templates → examples subdir (informational only).
    let examples_dir = user_soils_examples_dir();
    if std::fs::create_dir_all(&examples_dir).is_ok() {
        for tpl in CONTAINER_TEMPLATES {
            let path = examples_dir.join(format!("{}.toml", tpl.name));
            if path.exists() { continue; }
            let def = tpl.to_soil_def();
            let header = format!(
                "# {} container soil template\n\
                 # {}\n\
                 #\n\
                 # To activate: copy this file to the parent directory and add\n\
                 # \"{}\" to the soils list in petal.toml.\n\
                 #\n\
                 # Container runtime options: distrobox (default), podman, docker\n\n",
                tpl.name, tpl.description, tpl.name,
            );
            match toml::to_string_pretty(&def) {
                Ok(body) => { let _ = std::fs::write(&path, format!("{header}{body}")); }
                Err(e)   => eprintln!("warning: serialising template {}: {e}", tpl.name),
            }
        }
    }
}

pub fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    bootstrap();
    match cli.command {
        Commands::Install(args)  => install::run(args),
        Commands::Remove(args)   => remove::run(args),
        Commands::Upgrade(args)  => upgrade::run(args),
        Commands::Refresh(args)  => refresh::run(args),
        Commands::Seed(args)     => seed::run(args),
        Commands::Info(args)     => info::run(args),
        Commands::List(args)     => list::run(args),
        Commands::Stem(args)     => stem::run(args),
        Commands::Soil(args)     => soil::run(args),
        Commands::Fence(args)    => fence::run(args),
        Commands::Garden         => garden::run(),
        Commands::Lock(args)     => lock::run(args),
        Commands::Snapshot(args) => snapshot::run(args),
        Commands::Audit(args)    => audit::run(args),
        Commands::Verify(args)   => verify::run(args),
        Commands::Sync(args)     => sync::run(args),
    }
}
