use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils};
use crate::adapter::Adapter;

#[derive(ClapArgs)]
pub struct Args {
    /// Package to verify (omit for --all)
    pub package: Option<String>,
    /// Verify all installed packages
    #[arg(long)]
    pub all: bool,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let soils = resolve_soils(&config)?;

    match (&args.package, args.all) {
        (Some(pkg), _) => verify_one(&soils, pkg),
        (None, true)   => verify_all(&soils),
        (None, false)  => Err("specify a package or use --all to verify everything".into()),
    }
}

fn verify_one(
    soils: &[crate::config::SoilDef],
    package: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // Find which soil has this package and run verify on it.
    if let Ok(conn) = crate::db::open() {
        let plants = crate::db::find_plant(&conn, package)?;
        if let Some(plant) = plants.first() {
            if let Some(def) = soils.iter().find(|s| s.name == plant.soil) {
                println!("verifying '{}' in [{}] ...", package, def.name);
                return Adapter::new(def).verify(package);
            }
        }
    }
    // Fallback: try every soil until one works.
    for soil in soils {
        println!("verifying '{}' in [{}] ...", package, soil.name);
        if Adapter::new(soil).verify(package).is_ok() {
            return Ok(());
        }
    }
    Err(format!("package '{}' not found for verification", package).into())
}

fn verify_all(soils: &[crate::config::SoilDef]) -> Result<(), Box<dyn std::error::Error>> {
    let mut any_failed = false;
    for soil in soils {
        println!("verifying [{}] ...", soil.name);
        // For verify --all, we run verify on each soil with no package arg.
        // Most PMs don't support verifying all at once via the adapter script,
        // so we iterate over DB plants if available.
        if let Ok(conn) = crate::db::open() {
            let plants = crate::db::list_plants(&conn, Some(&soil.name))?;
            let adapter = Adapter::new(soil);
            for p in &plants {
                if let Err(e) = adapter.verify(&p.name) {
                    eprintln!("  FAIL: {} — {e}", p.name);
                    any_failed = true;
                }
            }
            println!("  checked {} packages", plants.len());
        } else {
            eprintln!("  no petal.db — run `petal sync` first");
        }
    }
    if any_failed {
        std::process::exit(1);
    }
    Ok(())
}
