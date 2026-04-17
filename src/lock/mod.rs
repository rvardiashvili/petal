// Lock: version pinning and environment export/import.
//
// Lockfile paths:
//   ~/.config/petal/petal.lock   (user)
//   /etc/petal/petal.lock        (system, checked first)
//
// Format: TOML with a [[pins]] array.
//
// Environment export produces a JSON file containing every installed
// package, its version, and its soil — suitable for reproducing the
// exact environment on another machine or after a fresh install.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ── Lockfile types ───────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Lockfile {
    #[serde(default)]
    pub pins: Vec<Pin>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pin {
    pub package: String,
    pub version: String,
    /// Optional: restrict pin to a specific soil. If absent, applies to all soils.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soil:    Option<String>,
}

// ── Environment export types ─────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Environment {
    pub exported_at: String,
    pub soils:       Vec<EnvSoil>,
    pub packages:    Vec<EnvPackage>,
    pub fences:      Vec<EnvFence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvSoil {
    pub name:    String,
    #[serde(rename = "type")]
    pub kind:    String,
    pub manager: String,
    pub trust:   String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvPackage {
    pub name:     String,
    pub version:  String,
    pub soil:     String,
    pub explicit: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvFence {
    pub name:        String,
    pub soil:        String,
    pub permissions: String,
}

// ── Path helpers ─────────────────────────────────────────────────────────────

fn system_lock_path() -> PathBuf { PathBuf::from("/etc/petal/petal.lock") }

fn user_lock_path() -> PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".config/petal/petal.lock")
}

// ── Lockfile I/O ─────────────────────────────────────────────────────────────

/// Load the merged lockfile (system + user, user wins on conflict).
pub fn load() -> Lockfile {
    let sys  = load_from(&system_lock_path());
    let user = load_from(&user_lock_path());
    match (sys, user) {
        (None, None)       => Lockfile::default(),
        (Some(s), None)    => s,
        (None, Some(u))    => u,
        (Some(mut s), Some(u)) => {
            // User pins override system pins for the same package.
            let user_pkgs: std::collections::HashSet<String> =
                u.pins.iter().map(|p| p.package.clone()).collect();
            s.pins.retain(|p| !user_pkgs.contains(&p.package));
            s.pins.extend(u.pins);
            s
        }
    }
}

fn load_from(path: &std::path::Path) -> Option<Lockfile> {
    std::fs::read_to_string(path).ok()
        .and_then(|s| toml::from_str(&s).ok())
}

/// Save the lockfile to the user path.
pub fn save(lock: &Lockfile) -> Result<(), Box<dyn std::error::Error>> {
    let path = user_lock_path();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, toml::to_string_pretty(lock)?)?;
    Ok(())
}

// ── Pin / Unpin ──────────────────────────────────────────────────────────────

/// Pin a package to a version. `spec` is "name@version".
pub fn pin(spec: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (package, version) = spec.split_once('@')
        .ok_or_else(|| format!("invalid pin format '{spec}' — use package@version"))?;

    let mut lock = load();

    // Remove existing pin for this package.
    lock.pins.retain(|p| p.package != package);
    lock.pins.push(Pin {
        package: package.into(),
        version: version.into(),
        soil:    None,
    });

    save(&lock)?;
    crate::audit::append("lock pin", package, version, "");
    Ok(())
}

/// Remove a pin for a package.
pub fn unpin(package: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut lock = load();
    let before = lock.pins.len();
    lock.pins.retain(|p| p.package != package);
    if lock.pins.len() == before {
        return Err(format!("package '{package}' is not pinned").into());
    }
    save(&lock)?;
    crate::audit::append("lock unpin", package, "", "");
    Ok(())
}

/// Check if a package is pinned.
pub fn is_pinned(package: &str) -> bool {
    load().pins.iter().any(|p| p.package == package)
}

/// Get all pinned package names.
pub fn pinned_packages() -> std::collections::HashSet<String> {
    load().pins.iter().map(|p| p.package.clone()).collect()
}

// ── Environment export ───────────────────────────────────────────────────────

/// Export the full current environment to JSON.
pub fn export_env() -> Result<String, Box<dyn std::error::Error>> {
    let config = crate::config::load_config()?;
    let soil_defs = crate::config::resolve_soils(&config)?;

    // Soils.
    let soils: Vec<EnvSoil> = soil_defs.iter().map(|s| EnvSoil {
        name:    s.name.clone(),
        kind:    format!("{:?}", s.kind).to_lowercase(),
        manager: s.manager.clone(),
        trust:   format!("{:?}", s.trust).to_lowercase(),
    }).collect();

    // Packages from DB.
    let packages = if let Ok(conn) = crate::db::open() {
        crate::db::list_plants(&conn, None)?
            .into_iter()
            .map(|p| EnvPackage {
                name:     p.name,
                version:  p.version,
                soil:     p.soil,
                explicit: p.explicit,
            })
            .collect()
    } else {
        Vec::new()
    };

    // Fences.
    let fences: Vec<EnvFence> = crate::fence::list_manifests()
        .into_iter()
        .map(|m| EnvFence {
            name:        m.name.clone(),
            soil:        m.soil.clone(),
            permissions: crate::fence::format_permissions_short(&m.permissions),
        })
        .collect();

    let env = Environment {
        exported_at: iso_now(),
        soils,
        packages,
        fences,
    };

    let json = serde_json::to_string_pretty(&env)?;
    crate::audit::append("lock export", "", "", "");
    Ok(json)
}

/// Import an environment from a JSON file. Returns a list of actions
/// the user should take (packages to install, soils to enable, etc.).
pub fn import_env(path: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let data = std::fs::read_to_string(path)?;
    let env: Environment = serde_json::from_str(&data)?;
    let mut actions = Vec::new();

    // Check what soils are needed.
    let config = crate::config::load_config()?;
    let current_soils: std::collections::HashSet<String> =
        config.soils.iter().cloned().collect();

    for soil in &env.soils {
        if !current_soils.contains(&soil.name) {
            actions.push(format!("enable soil: petal soil enable {}", soil.name));
        }
    }

    // Check which packages are missing.
    let conn = crate::db::open()?;
    let installed = crate::db::list_plants(&conn, None)?;
    let installed_set: std::collections::HashSet<(String, String)> = installed
        .iter()
        .map(|p| (p.name.clone(), p.soil.clone()))
        .collect();

    for pkg in &env.packages {
        if !pkg.explicit { continue; }
        if !installed_set.contains(&(pkg.name.clone(), pkg.soil.clone())) {
            actions.push(format!("install: petal install {} --soil {}", pkg.name, pkg.soil));
        }
    }

    // Check fences.
    let current_fences: std::collections::HashSet<String> =
        crate::fence::list_manifests().into_iter().map(|m| m.name).collect();
    for fence in &env.fences {
        if !current_fences.contains(&fence.name) {
            actions.push(format!(
                "fence install: petal fence install {} --soil {} --permissions {}",
                fence.name, fence.soil, fence.permissions
            ));
        }
    }

    crate::audit::append("lock import", path, "", &format!("{} actions", actions.len()));
    Ok(actions)
}

// ── Timestamp helper ─────────────────────────────────────────────────────────

fn iso_now() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = epoch_to_parts(secs);
    format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z")
}

fn epoch_to_parts(mut s: u64) -> (u64, u64, u64, u64, u64, u64) {
    let sec  = s % 60; s /= 60;
    let min  = s % 60; s /= 60;
    let hour = s % 24; s /= 24;
    let mut days = s;
    let mut year = 1970u64;
    loop {
        let dy = if is_leap(year) { 366 } else { 365 };
        if days < dy { break; }
        days -= dy;
        year += 1;
    }
    let months = if is_leap(year) {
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
    (year, month, days + 1, hour, min, sec)
}

fn is_leap(y: u64) -> bool { (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 }
