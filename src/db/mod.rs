// petal.db — SQLite database tracking Plants, Soils, and Grafts.
//
// Default path: ~/.local/share/petal/petal.db
// Override with $PETAL_DB.
//
// Three tables, matching the spec's core concepts:
//   plants — every package installed through petal or synced from the system
//   soils  — cached state of each active soil (last sync time, trust, etc.)
//   grafts — host paths exported from container/fence soils

use rusqlite::{Connection, params};
use std::path::PathBuf;

// ── Types ─────────────────────────────────────────────────────────────────────

/// A Plant: a package installed (or known) within a soil.
#[derive(Debug, Clone)]
pub struct Plant {
    pub name:        String,
    pub version:     String,
    pub soil:        String,
    pub description: Option<String>,
    /// Epoch seconds when petal installed this package; NULL if synced from outside petal.
    pub install_at:  Option<i64>,
    /// Epoch seconds of the last sync that saw this plant.
    pub synced_at:   i64,
    /// true = explicitly installed; false = pulled in as a dependency.
    pub explicit:    bool,
}

/// A Graft: a file exported from a container/fence soil to the host.
#[derive(Debug, Clone)]
pub struct Graft {
    pub plant:       String,
    pub soil:        String,
    pub host_path:   String,
    pub source_path: String,
    /// "binary", "desktop", or "lib"
    pub kind:        String,
}

// ── Open / migrate ────────────────────────────────────────────────────────────

/// Open (and initialise if new) the petal database.
pub fn open() -> Result<Connection, Box<dyn std::error::Error>> {
    let path = db_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let conn = Connection::open(&path)?;
    migrate(&conn)?;
    Ok(conn)
}

pub fn db_path() -> PathBuf {
    if let Ok(p) = std::env::var("PETAL_DB") {
        return PathBuf::from(p);
    }
    xdg_data_home().join("petal/petal.db")
}

fn xdg_data_home() -> PathBuf {
    std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").expect("HOME not set");
            PathBuf::from(home).join(".local/share")
        })
}

fn migrate(conn: &Connection) -> Result<(), Box<dyn std::error::Error>> {
    conn.execute_batch("
        CREATE TABLE IF NOT EXISTS soils (
            name        TEXT    PRIMARY KEY,
            kind        TEXT    NOT NULL,
            manager     TEXT    NOT NULL,
            trust       TEXT    NOT NULL,
            last_synced INTEGER
        );

        CREATE TABLE IF NOT EXISTS plants (
            name        TEXT    NOT NULL,
            version     TEXT    NOT NULL,
            soil        TEXT    NOT NULL REFERENCES soils(name),
            description TEXT,
            install_at  INTEGER,
            synced_at   INTEGER NOT NULL,
            explicit    INTEGER NOT NULL DEFAULT 1,
            PRIMARY KEY (name, soil)
        );

        CREATE INDEX IF NOT EXISTS idx_plants_soil ON plants(soil);
        CREATE INDEX IF NOT EXISTS idx_plants_name ON plants(name);

        CREATE TABLE IF NOT EXISTS grafts (
            plant       TEXT NOT NULL,
            soil        TEXT NOT NULL,
            host_path   TEXT NOT NULL PRIMARY KEY,
            source_path TEXT NOT NULL,
            kind        TEXT NOT NULL
        );

        CREATE INDEX IF NOT EXISTS idx_grafts_plant ON grafts(plant, soil);
    ")?;
    Ok(())
}

// ── Soils ─────────────────────────────────────────────────────────────────────

pub fn upsert_soil(
    conn: &Connection,
    name: &str,
    kind: &str,
    manager: &str,
    trust: &str,
    last_synced: i64,
) -> Result<(), Box<dyn std::error::Error>> {
    conn.execute(
        "INSERT INTO soils (name, kind, manager, trust, last_synced)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(name) DO UPDATE SET
             kind        = excluded.kind,
             manager     = excluded.manager,
             trust       = excluded.trust,
             last_synced = excluded.last_synced",
        params![name, kind, manager, trust, last_synced],
    )?;
    Ok(())
}

// ── Plants ────────────────────────────────────────────────────────────────────

/// Replace all plants for one soil with a fresh list (transactional).
/// `packages` is (name, version, description, explicit).
pub fn replace_plants(
    conn: &Connection,
    soil: &str,
    packages: &[(String, String, Option<String>, bool)],
    synced_at: i64,
) -> Result<(), Box<dyn std::error::Error>> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM plants WHERE soil = ?1", params![soil])?;
    for (name, version, description, explicit) in packages {
        tx.execute(
            "INSERT INTO plants (name, version, soil, description, synced_at, explicit)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(name, soil) DO UPDATE SET
                 version     = excluded.version,
                 description = excluded.description,
                 synced_at   = excluded.synced_at,
                 explicit    = excluded.explicit",
            params![name, version, soil, description, synced_at, *explicit as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Count plants in a soil. Returns 0 if the soil has no entries.
pub fn count_plants(conn: &Connection, soil: &str) -> Result<usize, Box<dyn std::error::Error>> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM plants WHERE soil = ?1",
        params![soil],
        |row| row.get(0),
    )?;
    Ok(count as usize)
}

/// Get all plant names for a soil (used for diff computation).
pub fn plant_names(conn: &Connection, soil: &str) -> Result<std::collections::HashSet<String>, Box<dyn std::error::Error>> {
    let mut stmt = conn.prepare("SELECT name FROM plants WHERE soil = ?1")?;
    let rows = stmt.query_map(params![soil], |row| row.get::<_, String>(0))?;
    Ok(rows.filter_map(|r| r.ok()).collect())
}

/// Return all plants, optionally filtered to one soil.
pub fn list_plants(
    conn: &Connection,
    soil: Option<&str>,
) -> Result<Vec<Plant>, Box<dyn std::error::Error>> {
    let mut stmt = match soil {
        Some(_) => conn.prepare(
            "SELECT name, version, soil, description, install_at, synced_at, explicit
             FROM plants WHERE soil = ?1 ORDER BY name",
        )?,
        None => conn.prepare(
            "SELECT name, version, soil, description, install_at, synced_at, explicit
             FROM plants ORDER BY soil, name",
        )?,
    };

    let map_row = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Plant> {
        Ok(Plant {
            name:        row.get(0)?,
            version:     row.get(1)?,
            soil:        row.get(2)?,
            description: row.get(3)?,
            install_at:  row.get(4)?,
            synced_at:   row.get(5)?,
            explicit:    row.get::<_, i64>(6)? != 0,
        })
    };

    let rows = match soil {
        Some(s) => stmt.query_map(params![s], map_row)?,
        None    => stmt.query_map([], map_row)?,
    };
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

/// Look up a package by name across all soils.
pub fn find_plant(
    conn: &Connection,
    name: &str,
) -> Result<Vec<Plant>, Box<dyn std::error::Error>> {
    let mut stmt = conn.prepare(
        "SELECT name, version, soil, description, install_at, synced_at, explicit
         FROM plants WHERE name = ?1 ORDER BY soil",
    )?;
    let rows = stmt.query_map(params![name], |row| Ok(Plant {
        name:        row.get(0)?,
        version:     row.get(1)?,
        soil:        row.get(2)?,
        description: row.get(3)?,
        install_at:  row.get(4)?,
        synced_at:   row.get(5)?,
        explicit:    row.get::<_, i64>(6)? != 0,
    }))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}

// ── Grafts ────────────────────────────────────────────────────────────────────

pub fn upsert_graft(conn: &Connection, g: &Graft) -> Result<(), Box<dyn std::error::Error>> {
    conn.execute(
        "INSERT INTO grafts (plant, soil, host_path, source_path, kind)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(host_path) DO UPDATE SET
             plant       = excluded.plant,
             soil        = excluded.soil,
             source_path = excluded.source_path,
             kind        = excluded.kind",
        params![g.plant, g.soil, g.host_path, g.source_path, g.kind],
    )?;
    Ok(())
}

pub fn list_grafts_for(
    conn: &Connection,
    plant: &str,
    soil: &str,
) -> Result<Vec<Graft>, Box<dyn std::error::Error>> {
    let mut stmt = conn.prepare(
        "SELECT plant, soil, host_path, source_path, kind
         FROM grafts WHERE plant = ?1 AND soil = ?2",
    )?;
    let rows = stmt.query_map(params![plant, soil], |row| Ok(Graft {
        plant:       row.get(0)?,
        soil:        row.get(1)?,
        host_path:   row.get(2)?,
        source_path: row.get(3)?,
        kind:        row.get(4)?,
    }))?;
    Ok(rows.collect::<Result<Vec<_>, _>>()?)
}
