use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils};
use crate::adapter::Adapter;

/// Refresh the package database for all (or one) soil without upgrading anything.
/// This is the equivalent of `pacman -Sy`, `apt-get update`, `dnf makecache`, etc.
#[derive(ClapArgs)]
pub struct Args {
    /// Only refresh a specific soil
    #[arg(long)]
    pub soil: Option<String>,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let mut soils = resolve_soils(&config)?;

    if let Some(ref name) = args.soil {
        soils.retain(|s| &s.name == name);
        if soils.is_empty() {
            return Err(format!("soil '{name}' not found or not enabled").into());
        }
    }

    for soil in &soils {
        println!("refreshing [{}] ...", soil.name);
        match Adapter::new(soil).refresh() {
            Ok(())  => println!("[{}] database up to date", soil.name),
            Err(e)  => eprintln!("[{}] refresh error: {e}", soil.name),
        }
    }

    Ok(())
}
