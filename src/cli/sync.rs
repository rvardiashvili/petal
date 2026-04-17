use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, SoilDef};
use crate::adapter::Adapter;
use crate::db;

#[derive(ClapArgs)]
pub struct Args {
    /// Only sync a specific soil (default: sync all)
    #[arg(long)]
    pub soil: Option<String>,
    /// Print what would be imported without writing to the db
    #[arg(long)]
    pub dry_run: bool,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let mut soils = resolve_soils(&config)?;

    if soils.is_empty() {
        return Err("no soils are configured".into());
    }

    if let Some(ref name) = args.soil {
        soils.retain(|s| &s.name == name);
        if soils.is_empty() {
            return Err(format!("soil '{name}' not found or not enabled").into());
        }
    }

    if args.dry_run {
        for soil in &soils {
            println!("syncing [{}] ...", soil.name);
            let adapter = Adapter::new(soil);
            match adapter.list_installed() {
                Ok(plants) => {
                    println!("  found {} plants", plants.len());
                    for p in plants.iter().take(10) {
                        println!("  {} {}", p.name, p.version);
                    }
                    if plants.len() > 10 {
                        println!("  … {} more", plants.len() - 10);
                    }
                }
                Err(e) => eprintln!("  error: {e}"),
            }
        }
        return Ok(());
    }

    // Fetch installed package lists from all soils in parallel.
    // Convert errors to String inside threads to satisfy Send.
    let results: Vec<_> = std::thread::scope(|scope| {
        let handles: Vec<_> = soils.iter().map(|soil| {
            scope.spawn(move || {
                let adapter = Adapter::new(soil);
                let result = adapter.list_installed().map_err(|e| e.to_string());
                (soil, result)
            })
        }).collect();
        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    });

    // Write to DB sequentially (SQLite is single-writer).
    let conn = db::open()?;
    let now = epoch_now();
    for (soil, result) in &results {
        println!("syncing [{}] ...", soil.name);
        match result {
            Ok(plants) => {
                let old_names = db::plant_names(&conn, &soil.name).unwrap_or_default();
                let old_count = old_names.len();

                let kind  = format!("{:?}", soil.kind).to_lowercase();
                let trust = format!("{:?}", soil.trust).to_lowercase();
                db::upsert_soil(&conn, &soil.name, &kind, &soil.manager, &trust, now)?;

                let rows: Vec<(String, String, Option<String>, bool)> = plants.iter()
                    .map(|p| (p.name.clone(), p.version.clone(), p.description.clone(), p.explicit))
                    .collect();
                let new_names: std::collections::HashSet<String> = plants.iter().map(|p| p.name.clone()).collect();
                let new_count = new_names.len();
                db::replace_plants(&conn, &soil.name, &rows, now)?;

                let added:   Vec<&String> = new_names.difference(&old_names).collect();
                let removed: Vec<&String> = old_names.difference(&new_names).collect();

                if old_count == 0 {
                    println!("  {} plants", new_count);
                } else {
                    print!("  {} plants", new_count);
                    if !added.is_empty() || !removed.is_empty() {
                        let mut parts = Vec::new();
                        if !added.is_empty()   { parts.push(format!("+{} added", added.len())); }
                        if !removed.is_empty() { parts.push(format!("-{} removed", removed.len())); }
                        parts.push(format!("{} unchanged", new_count.saturating_sub(added.len())));
                        print!(" ({})", parts.join(", "));
                    } else {
                        print!(" (no changes)");
                    }
                    println!();
                    if !added.is_empty() && added.len() <= 10 {
                        for name in &added { println!("    + {}", name); }
                    }
                    if !removed.is_empty() && removed.len() <= 10 {
                        for name in &removed { println!("    - {}", name); }
                    }
                }
            }
            Err(e) => eprintln!("  error: {e}"),
        }
    }

    println!("\ndone. db: {}", db::db_path().display());
    Ok(())
}

/// Sync a single soil into petal.db, printing a diff of what changed.
/// This is the shared core used by `petal sync`, and called automatically
/// after `petal install` and `petal remove`.
pub fn sync_soil(soil: &SoilDef) -> Result<(), Box<dyn std::error::Error>> {
    let conn = db::open()?;
    let now  = epoch_now();

    println!("syncing [{}] ...", soil.name);

    // Snapshot old state for diff.
    let old_names = db::plant_names(&conn, &soil.name).unwrap_or_default();
    let old_count = old_names.len();

    // Query the PM for currently installed packages.
    let adapter = Adapter::new(soil);
    let plants = match adapter.list_installed() {
        Ok(p)  => p,
        Err(e) => { eprintln!("  error: {e}"); return Ok(()); }
    };

    let new_names: std::collections::HashSet<String> =
        plants.iter().map(|p| p.name.clone()).collect();
    let new_count = new_names.len();

    // Write to DB.
    let kind  = format!("{:?}", soil.kind).to_lowercase();
    let trust = format!("{:?}", soil.trust).to_lowercase();
    db::upsert_soil(&conn, &soil.name, &kind, &soil.manager, &trust, now)?;

    let rows: Vec<(String, String, Option<String>, bool)> = plants
        .into_iter()
        .map(|p| (p.name, p.version, p.description, p.explicit))
        .collect();
    db::replace_plants(&conn, &soil.name, &rows, now)?;

    // Compute and print diff.
    let added:   Vec<&String> = new_names.difference(&old_names).collect();
    let removed: Vec<&String> = old_names.difference(&new_names).collect();

    if old_count == 0 {
        // First sync — no meaningful diff, just show total.
        println!("  {} plants", new_count);
    } else {
        print!("  {} plants", new_count);
        if !added.is_empty() || !removed.is_empty() {
            print!(" (");
            let mut parts = Vec::new();
            if !added.is_empty() {
                parts.push(format!("+{} added", added.len()));
            }
            if !removed.is_empty() {
                parts.push(format!("-{} removed", removed.len()));
            }
            let unchanged = new_count.saturating_sub(added.len());
            if !added.is_empty() || !removed.is_empty() {
                parts.push(format!("{} unchanged", unchanged));
            }
            print!("{}", parts.join(", "));
            print!(")");
        } else {
            print!(" (no changes)");
        }
        println!();

        // Show individual names for small diffs.
        if !added.is_empty() && added.len() <= 10 {
            for name in &added {
                println!("    + {}", name);
            }
        }
        if !removed.is_empty() && removed.len() <= 10 {
            for name in &removed {
                println!("    - {}", name);
            }
        }
    }

    Ok(())
}

fn epoch_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
