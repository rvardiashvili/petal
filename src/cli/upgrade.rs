use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, SoilDef};
use crate::adapter::Adapter;
use crate::audit;

#[derive(ClapArgs)]
pub struct Args {
    /// Package to upgrade (omit for --all)
    pub package: Option<String>,
    /// Upgrade all packages across all soils
    #[arg(long)]
    pub all: bool,
    /// Only upgrade packages from this soil
    #[arg(long)]
    pub soil: Option<String>,
    /// Skip pre-upgrade snapshot
    #[arg(long)]
    pub no_snapshot: bool,
    /// Auto-accept PM prompts (passes --noconfirm/-y to the underlying PM)
    #[arg(long)]
    pub yes: bool,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    // Validate arguments before doing any work (including snapshots).
    if args.package.is_none() && !args.all {
        return Err("specify a package or use --all to upgrade everything".into());
    }

    let config = load_config()?;
    let mut soils = resolve_soils(&config)?;

    if let Some(ref name) = args.soil {
        soils.retain(|s| &s.name == name);
        if soils.is_empty() {
            return Err(format!("soil '{name}' not found or not enabled").into());
        }
    }

    if !args.no_snapshot {
        let op = match &args.package {
            Some(pkg) => format!("upgrade {pkg}"),
            None      => "upgrade --all".into(),
        };
        match crate::snapshot::auto_snapshot(&op) {
            Ok(Some(m)) => println!("snapshot '{}' created", m.name),
            Ok(None)    => {}
            Err(e)      => eprintln!("warning: auto-snapshot failed: {e}"),
        }
    }

    match &args.package {
        Some(pkg) => update_one(&soils, pkg, args.yes),
        None      => update_all(&soils, args.yes),
    }
}

fn update_one(soils: &[SoilDef], package: &str, yes: bool) -> Result<(), Box<dyn std::error::Error>> {
    // Check if the package is pinned.
    if crate::lock::is_pinned(package) {
        return Err(format!(
            "package '{package}' is pinned — run `petal lock --unlock {package}` to unpin"
        ).into());
    }

    let soil = find_soil_for(soils, package)?;
    println!("updating '{}' from [{}] ...", package, soil.name);
    Adapter::with_yes(&soil, yes).install(package)?;
    audit::append("update", package, &soil.name, "ok");
    println!("updated '{}'", package);
    Ok(())
}

fn update_all(soils: &[SoilDef], yes: bool) -> Result<(), Box<dyn std::error::Error>> {
    let pinned = crate::lock::pinned_packages();
    if !pinned.is_empty() {
        println!("skipping {} pinned package(s): {}",
            pinned.len(),
            pinned.iter().cloned().collect::<Vec<_>>().join(", "));
    }

    for soil in soils {
        println!("refreshing [{}] ...", soil.name);
        let adapter = Adapter::with_yes(soil, yes);
        if let Err(e) = adapter.refresh() {
            eprintln!("[{}] refresh warning: {e}", soil.name);
        }
        println!("upgrading [{}] ...", soil.name);
        match adapter.update() {
            Ok(()) => {
                audit::append("update-all", "--all", &soil.name, "ok");
                println!("[{}] up to date", soil.name);
            }
            Err(e) => {
                audit::append("update-all-failed", "--all", &soil.name, &e.to_string());
                eprintln!("[{}] update error: {e}", soil.name);
            }
        }
    }
    Ok(())
}

fn find_soil_for(soils: &[SoilDef], package: &str) -> Result<SoilDef, Box<dyn std::error::Error>> {
    if let Ok(conn) = crate::db::open() {
        let plants = crate::db::find_plant(&conn, package)?;
        if let Some(plant) = plants.first() {
            if let Some(def) = soils.iter().find(|s| s.name == plant.soil) {
                return Ok(def.clone());
            }
        }
    }
    for soil in soils {
        if let Ok(results) = Adapter::new(soil).search(package) {
            if results.iter().any(|r| r.name.eq_ignore_ascii_case(package)) {
                return Ok(soil.clone());
            }
        }
    }
    Err(format!("package '{}' not found", package).into())
}
