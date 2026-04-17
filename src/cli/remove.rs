use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, SoilKind};
use crate::adapter::Adapter;
use crate::db;
use crate::audit;

#[derive(ClapArgs)]
pub struct Args {
    /// Package to remove
    pub package: String,
    /// Also remove config files within the soil
    #[arg(long)]
    pub purge: bool,
    /// Skip pre-remove snapshot
    #[arg(long)]
    pub no_snapshot: bool,
    /// Auto-accept PM prompts (passes --noconfirm/-y to the underlying PM)
    #[arg(long)]
    pub yes: bool,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    // Find which soil currently has this package installed.
    let soil_def = find_installed_soil(&args.package)?;

    if !args.no_snapshot {
        match crate::snapshot::auto_snapshot(&format!("remove {}", args.package)) {
            Ok(Some(m)) => println!("snapshot '{}' created", m.name),
            Ok(None)    => {}
            Err(e)      => eprintln!("warning: auto-snapshot failed: {e}"),
        }
    }

    println!("removing '{}' from [{}] ...", args.package, soil_def.name);

    let adapter = Adapter::with_yes(&soil_def, args.yes);
    adapter.remove(&args.package)?;

    // Remove grafts if container soil (stub).
    if soil_def.kind == SoilKind::Container {
        eprintln!("note: graft cleanup not yet implemented");
    }

    audit::append("remove", &args.package, &soil_def.name, if args.purge { "purge" } else { "ok" });
    println!("removed '{}'", args.package);

    // Auto-resync so petal.db reflects the removal.
    super::sync::sync_soil(&soil_def)?;

    Ok(())
}

/// Find the soil that has this package installed, checking petal.db first,
/// then falling back to a waterfall search across enabled soils.
fn find_installed_soil(package: &str) -> Result<crate::config::SoilDef, Box<dyn std::error::Error>> {
    // Check petal.db first.
    if let Ok(conn) = db::open() {
        let plants = db::find_plant(&conn, package)?;
        if !plants.is_empty() {
            let config = load_config()?;
            let soils = resolve_soils(&config)?;
            if let Some(def) = soils.iter().find(|s| s.name == plants[0].soil) {
                return Ok(def.clone());
            }
        }
    }

    // DB miss — search enabled soils for the package.
    let config = load_config()?;
    let soils = resolve_soils(&config)?;
    for soil in &soils {
        let adapter = Adapter::new(soil);
        if let Ok(results) = adapter.search(package) {
            if results.iter().any(|r| r.name.eq_ignore_ascii_case(package)) {
                return Ok(soil.clone());
            }
        }
    }

    Err(format!("package '{}' is not installed in any enabled soil", package).into())
}
