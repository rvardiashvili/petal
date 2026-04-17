use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, SoilKind};
use crate::adapter::Adapter;
use crate::db;

#[derive(ClapArgs)]
pub struct Args {
    pub package: String,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let conn = db::open()?;
    let plants = db::find_plant(&conn, &args.package)?;

    if plants.is_empty() {
        return Err(format!(
            "package '{}' not found in petal.db\n\
             tip: run `petal sync` to import installed packages, or `petal seed {}` to search",
            args.package, args.package
        ).into());
    }

    let config = load_config()?;
    let soils  = resolve_soils(&config)?;

    for plant in &plants {
        let soil_def = soils.iter().find(|s| s.name == plant.soil);

        // ── Petal metadata ────────────────────────────────────────────────
        println!("{} {}", plant.name, plant.version);
        println!("{}", "─".repeat(40));

        if let Some(def) = soil_def {
            let kind  = format!("{:?}", def.kind).to_lowercase();
            let trust = format!("{:?}", def.trust).to_lowercase();
            println!("  soil:      {} ({})", def.name, kind);
            println!("  trust:     {}", trust);
            if def.kind == SoilKind::Container {
                let runtime = format!("{:?}", def.container_runtime.clone().unwrap_or_default()).to_lowercase();
                println!("  container: {} / {}", runtime, def.resolved_container_name());
                if let Some(ref img) = def.image {
                    println!("  image:     {}", img);
                }
            }
        } else {
            println!("  soil:      {} (definition missing)", plant.soil);
        }

        let explicit = if plant.explicit { "explicit" } else { "dependency" };
        println!("  status:    {}", explicit);
        if let Some(desc) = &plant.description {
            println!("  summary:   {}", desc);
        }
        if let Some(ts) = plant.install_at {
            println!("  installed: {}", format_epoch(ts));
        }
        println!("  synced:    {}", format_epoch(plant.synced_at));

        let grafts = db::list_grafts_for(&conn, &plant.name, &plant.soil)?;
        if !grafts.is_empty() {
            println!("  grafts:");
            for g in &grafts {
                println!("    {} → {} ({})", g.host_path, g.source_path, g.kind);
            }
        }

        // ── Package manager detail ────────────────────────────────────────
        if let Some(def) = soil_def {
            println!();
            Adapter::new(def).info(&args.package).ok();
        }

        println!();
    }

    Ok(())
}

fn format_epoch(secs: i64) -> String {
    if secs == 0 { return "unknown".to_string(); }
    let s = secs as u64;
    let sec  = s % 60;
    let min  = (s / 60) % 60;
    let hour = (s / 3600) % 24;
    let mut days = s / 86400;
    let mut year = 1970u64;
    loop {
        let dy = if is_leap(year) { 366 } else { 365 };
        if days < dy { break; }
        days -= dy;
        year += 1;
    }
    let months: [u64; 12] = if is_leap(year) {
        [31,29,31,30,31,30,31,31,30,31,30,31]
    } else {
        [31,28,31,30,31,30,31,31,30,31,30,31]
    };
    let mut month = 1u64;
    for &dm in &months {
        if days < dm { break; }
        days -= dm;
        month += 1;
    }
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC", year, month, days + 1, hour, min, sec)
}

fn is_leap(y: u64) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}
