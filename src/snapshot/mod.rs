// Snapshot: full-system snapshots via btrfs subvolumes (compressed tar fallback).
// Auto-triggered before install/remove/upgrade. Stores metadata JSON alongside.
//
// Snapshot storage:
//   btrfs:  /.petal-snapshots/<name>  (btrfs subvolume snapshot)
//   tar:    /var/lib/petal/snapshots/<name>.tar.zst  (fallback)
//   user:   ~/.local/share/petal/snapshots/<name>.tar.zst  (non-root fallback)
//
// Metadata is stored as <name>.json next to the snapshot.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::collections::HashMap;

// ── Snapshot metadata ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotMeta {
    pub name:            String,
    /// "auto" or "manual"
    pub trigger:         String,
    /// Human-readable description of what triggered this snapshot.
    pub operation:       String,
    pub timestamp:       String,
    /// Soils that were included (container soils get their own commit).
    #[serde(default)]
    pub includes_soils:  Vec<String>,
    /// Backend used: "btrfs" or "tar"
    pub backend:         String,
    /// Absolute path to the snapshot data (subvol dir or tar file).
    pub path:            String,
}

// ── Backend detection ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Backend {
    Btrfs,
    Tar,
}

/// Check whether the root filesystem is btrfs and we can create subvolumes.
pub fn detect_backend() -> Backend {
    let out = Command::new("stat").args(["-f", "--format=%T", "/"]).output();
    if let Ok(o) = out {
        let fs = String::from_utf8_lossy(&o.stdout).trim().to_lowercase();
        if fs == "btrfs" {
            // Verify btrfs binary exists.
            if bin_exists("btrfs") {
                return Backend::Btrfs;
            }
        }
    }
    Backend::Tar
}

fn bin_exists(name: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(name).is_file()))
        .unwrap_or(false)
}

// ── Path helpers ─────────────────────────────────────────────────────────────

fn btrfs_snapshot_dir() -> PathBuf {
    PathBuf::from("/.petal-snapshots")
}

fn tar_snapshot_dir() -> PathBuf {
    // Try system dir first, fall back to user dir.
    let sys = PathBuf::from("/var/lib/petal/snapshots");
    if sys.exists() || std::fs::create_dir_all(&sys).is_ok() {
        return sys;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    PathBuf::from(home).join(".local/share/petal/snapshots")
}

fn snapshot_base_dir(backend: Backend) -> PathBuf {
    match backend {
        Backend::Btrfs => btrfs_snapshot_dir(),
        Backend::Tar   => tar_snapshot_dir(),
    }
}

fn meta_path(base: &Path, name: &str) -> PathBuf {
    base.join(format!("{name}.json"))
}

// ── Timestamp helper ─────────────────────────────────────────────────────────

fn timestamp_tag() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, mo, d, h, mi, s) = epoch_to_parts(secs);
    format!("{y:04}{mo:02}{d:02}T{h:02}{mi:02}{s:02}")
}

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

// ── Package manifest (embedded in tar snapshots) ─────────────────────────────

/// Frozen record of every installed package at snapshot time.
/// Written as `packages.json` inside the tar archive so restore can diff
/// against current state and tell you exactly what changed.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PackageManifest {
    pub timestamp: String,
    /// soil name → list of packages
    pub soils:     HashMap<String, Vec<ManifestPackage>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManifestPackage {
    pub name:     String,
    pub version:  String,
    pub explicit: bool,
}

/// Dump the current package list from the DB into a temporary JSON file.
/// Returns the path to the temp file (caller must clean up).
fn dump_package_manifest() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let mut soils_map: HashMap<String, Vec<ManifestPackage>> = HashMap::new();

    if let Ok(conn) = crate::db::open() {
        let plants = crate::db::list_plants(&conn, None)?;
        for p in plants {
            soils_map.entry(p.soil.clone()).or_default().push(ManifestPackage {
                name:     p.name,
                version:  p.version,
                explicit: p.explicit,
            });
        }
    }

    let manifest = PackageManifest {
        timestamp: iso_now(),
        soils:     soils_map,
    };

    let tmp = std::env::temp_dir().join("petal-snapshot-packages.json");
    std::fs::write(&tmp, serde_json::to_string_pretty(&manifest)?)?;
    Ok(tmp)
}

/// Load the package manifest from inside a tar archive.
fn load_manifest_from_tar(archive: &Path) -> Result<Option<PackageManifest>, Box<dyn std::error::Error>> {
    let compress_flag = if archive.to_string_lossy().ends_with(".tar.zst") { "--zstd" } else { "-z" };
    let out = Command::new("tar")
        .arg(compress_flag)
        .arg("-xf")
        .arg(archive)
        .arg("-O")  // extract to stdout
        .arg("packages.json")
        .output()?;
    if !out.status.success() {
        return Ok(None);
    }
    let data = String::from_utf8_lossy(&out.stdout);
    Ok(serde_json::from_str(&data).ok())
}

// ── Core operations ──────────────────────────────────────────────────────────

/// Create a snapshot. Returns the metadata on success.
pub fn create(
    name: Option<&str>,
    trigger: &str,
    operation: &str,
) -> Result<SnapshotMeta, Box<dyn std::error::Error>> {
    let backend = detect_backend();
    let base = snapshot_base_dir(backend);
    std::fs::create_dir_all(&base)?;

    let snap_name = name.map(String::from).unwrap_or_else(|| {
        format!("{trigger}-{op}-{ts}",
            trigger = trigger,
            op = operation.replace(' ', "-").chars().take(30).collect::<String>(),
            ts = timestamp_tag())
    });

    // Check for duplicates.
    if meta_path(&base, &snap_name).exists() {
        return Err(format!("snapshot '{snap_name}' already exists").into());
    }

    let snap_path = match backend {
        Backend::Btrfs => create_btrfs(&base, &snap_name)?,
        Backend::Tar   => create_tar(&base, &snap_name)?,
    };

    // Collect active soil names.
    let soils = crate::config::load_config()
        .map(|c| c.soils)
        .unwrap_or_default();

    let meta = SnapshotMeta {
        name:           snap_name.clone(),
        trigger:        trigger.into(),
        operation:      operation.into(),
        timestamp:      iso_now(),
        includes_soils: soils,
        backend:        format!("{backend:?}").to_lowercase(),
        path:           snap_path.to_string_lossy().into(),
    };

    std::fs::write(
        meta_path(&base, &snap_name),
        serde_json::to_string_pretty(&meta)?,
    )?;

    crate::audit::append("snapshot create", &snap_name, &meta.backend, trigger);
    Ok(meta)
}

fn create_btrfs(base: &Path, name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let dest = base.join(name);
    let s = Command::new("btrfs")
        .args(["subvolume", "snapshot", "-r", "/"])
        .arg(&dest)
        .status()?;
    if !s.success() {
        return Err("btrfs subvolume snapshot failed (need root?)".into());
    }
    Ok(dest)
}

fn create_tar(base: &Path, name: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let dest = base.join(format!("{name}.tar.zst"));
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    let mut sources: Vec<String> = Vec::new();

    // ── 1. Petal state directories ───────────────────────────────────────────

    // Petal config (soils, fences, lockfile, petal.toml).
    let cfg = format!("{home}/.config/petal");
    if Path::new(&cfg).exists() { sources.push(cfg); }

    // Petal data (db, adapters, audit log).
    let data = format!("{home}/.local/share/petal");
    if Path::new(&data).exists() { sources.push(data); }

    // System petal config if readable.
    if Path::new("/etc/petal").exists() { sources.push("/etc/petal".into()); }

    // ── 2. User config directories ───────────────────────────────────────────
    // Capture common app config so a restore brings back settings, not just
    // the package list.  Only dirs that exist are included.

    for dir in [
        ".config/autostart",
        ".config/dconf",
        ".config/environment.d",
        ".config/fish",
        ".config/fontconfig",
        ".config/gtk-3.0",
        ".config/gtk-4.0",
        ".config/htop",
        ".config/kitty",
        ".config/mimeapps.list",
        ".config/nvim",
        ".config/systemd/user",
        ".config/zsh",
        ".bashrc",
        ".zshrc",
        ".profile",
    ] {
        let full = format!("{home}/{dir}");
        if Path::new(&full).exists() { sources.push(full); }
    }

    // ── 3. Package manifest ──────────────────────────────────────────────────
    // Dump every installed package (name, version, soil, explicit) from
    // the DB into packages.json so restore can diff against current state.

    let manifest_tmp = dump_package_manifest()?;

    if sources.is_empty() {
        let _ = std::fs::remove_file(&manifest_tmp);
        return Err("no petal state directories found to snapshot".into());
    }

    // Prefer zstd compression, fall back to gzip.
    let (compress_flag, ext_actual) = if bin_exists("zstd") {
        ("--zstd", dest.clone())
    } else {
        let gz_dest = base.join(format!("{name}.tar.gz"));
        ("-z", gz_dest)
    };

    // Use --transform to store the temp manifest as "packages.json" at
    // the archive root, regardless of its actual temp path.
    let manifest_tmp_str = manifest_tmp.to_string_lossy().to_string();
    // Strip leading slash for the transform pattern.
    let manifest_in_tar = manifest_tmp_str.trim_start_matches('/');
    let transform = format!("s|^{}$|packages.json|", manifest_in_tar.replace('/', "\\/"));

    let s = Command::new("tar")
        .arg(compress_flag)
        .arg("-cf")
        .arg(&ext_actual)
        .arg("--transform")
        .arg(&transform)
        .args(&sources)
        .arg(&manifest_tmp_str)
        .stderr(std::process::Stdio::null())
        .status()?;

    // Clean up temp manifest.
    let _ = std::fs::remove_file(&manifest_tmp);

    if !s.success() {
        return Err("tar snapshot failed".into());
    }
    Ok(ext_actual)
}

/// List all snapshots, sorted by timestamp (newest first).
pub fn list_snapshots() -> Result<Vec<SnapshotMeta>, Box<dyn std::error::Error>> {
    let mut all = Vec::new();

    for backend in [Backend::Btrfs, Backend::Tar] {
        let base = snapshot_base_dir(backend);
        if !base.exists() { continue; }
        if let Ok(entries) = std::fs::read_dir(&base) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("json") {
                    if let Ok(data) = std::fs::read_to_string(&path) {
                        if let Ok(meta) = serde_json::from_str::<SnapshotMeta>(&data) {
                            all.push(meta);
                        }
                    }
                }
            }
        }
    }

    all.sort_by(|a, b| b.timestamp.cmp(&a.timestamp));
    Ok(all)
}

/// Load metadata for a single snapshot by name.
pub fn get_snapshot(name: &str) -> Result<SnapshotMeta, Box<dyn std::error::Error>> {
    for backend in [Backend::Btrfs, Backend::Tar] {
        let base = snapshot_base_dir(backend);
        let mp = meta_path(&base, name);
        if mp.exists() {
            let data = std::fs::read_to_string(&mp)?;
            return Ok(serde_json::from_str(&data)?);
        }
    }
    Err(format!("snapshot '{name}' not found").into())
}

/// Restore a snapshot.
pub fn restore(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let meta = get_snapshot(name)?;

    match meta.backend.as_str() {
        "btrfs" => restore_btrfs(&meta)?,
        _       => restore_tar(&meta)?,
    }

    crate::audit::append("snapshot restore", name, &meta.backend, &meta.operation);
    Ok(())
}

fn restore_btrfs(meta: &SnapshotMeta) -> Result<(), Box<dyn std::error::Error>> {
    // Btrfs restore: create a writable snapshot from the read-only one,
    // then advise the user to update their bootloader.
    let restore_name = format!("{}-restored", meta.name);
    let dest = btrfs_snapshot_dir().join(&restore_name);
    let s = Command::new("btrfs")
        .args(["subvolume", "snapshot"])
        .arg(&meta.path)
        .arg(&dest)
        .status()?;
    if !s.success() {
        return Err("btrfs restore failed".into());
    }
    println!("restored btrfs snapshot to {}", dest.display());
    println!("NOTE: update your bootloader's subvolume reference to complete the rollback");
    println!("      a reboot is required if the root subvolume was restored");
    Ok(())
}

fn restore_tar(meta: &SnapshotMeta) -> Result<(), Box<dyn std::error::Error>> {
    let archive = Path::new(&meta.path);
    if !archive.exists() {
        return Err(format!("snapshot archive not found: {}", meta.path).into());
    }

    // Load the package manifest BEFORE extracting so we can diff afterwards.
    let old_manifest = load_manifest_from_tar(archive)?;

    // Detect compression from extension.
    let compress_flag = if meta.path.ends_with(".tar.zst") {
        "--zstd"
    } else {
        "-z"
    };

    // Extract over the existing paths (restoring petal state + config dirs).
    // Exclude the temp packages.json — it's only for diffing, not restoring.
    let s = Command::new("tar")
        .arg(compress_flag)
        .arg("-xf")
        .arg(archive)
        .arg("-C")
        .arg("/")
        .args(["--exclude", "packages.json"])
        .status()?;
    if !s.success() {
        return Err("tar restore failed".into());
    }
    println!("restored petal state and config from '{}'", meta.name);

    // Show package diff: what's installed now vs what was installed at snapshot time.
    if let Some(manifest) = old_manifest {
        let pkg_changes = diff_packages(&manifest)?;
        if !pkg_changes.is_empty() {
            println!("\npackages changed since this snapshot:");
            for line in &pkg_changes {
                println!("  {line}");
            }
            println!("\nrun `petal sync` to reconcile the database, then install/remove as needed");
        }
    }

    Ok(())
}

/// Delete a snapshot.
pub fn remove(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let meta = get_snapshot(name)?;

    match meta.backend.as_str() {
        "btrfs" => {
            let s = Command::new("btrfs")
                .args(["subvolume", "delete"])
                .arg(&meta.path)
                .status()?;
            if !s.success() {
                return Err("btrfs subvolume delete failed".into());
            }
        }
        _ => {
            let archive = Path::new(&meta.path);
            if archive.exists() {
                std::fs::remove_file(archive)?;
            }
        }
    }

    // Remove metadata JSON.
    for backend in [Backend::Btrfs, Backend::Tar] {
        let mp = meta_path(&snapshot_base_dir(backend), name);
        let _ = std::fs::remove_file(mp);
    }

    crate::audit::append("snapshot rm", name, &meta.backend, "");
    Ok(())
}

/// Show what changed between a snapshot and the current state.
/// For tar snapshots, compares the embedded package manifest against the live DB.
pub fn diff(name: &str) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let meta = get_snapshot(name)?;
    let mut changes = Vec::new();

    match meta.backend.as_str() {
        "btrfs" => {
            let out = Command::new("btrfs")
                .args(["subvolume", "find-new", &meta.path, "999999999"])
                .output()?;
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                for line in stdout.lines() {
                    if !line.trim().is_empty() {
                        changes.push(line.trim().to_string());
                    }
                }
            }
            if changes.is_empty() {
                changes.push("no btrfs generation changes detected (or same generation)".into());
            }
        }
        _ => {
            let archive = Path::new(&meta.path);

            // ── Package diff (primary) ───────────────────────────────────
            if let Some(manifest) = load_manifest_from_tar(archive)? {
                let pkg_changes = diff_packages(&manifest)?;
                if pkg_changes.is_empty() {
                    changes.push("packages: no changes since snapshot".into());
                } else {
                    changes.push("packages:".into());
                    changes.extend(pkg_changes);
                }
            } else {
                changes.push("packages: no manifest in snapshot (old format)".into());
            }

            // ── File diff (secondary) ────────────────────────────────────
            let compress_flag = if meta.path.ends_with(".tar.zst") { "--zstd" } else { "-z" };
            let out = Command::new("tar")
                .arg(compress_flag)
                .arg("-tf")
                .arg(&meta.path)
                .output()?;
            if out.status.success() {
                let stdout = String::from_utf8_lossy(&out.stdout);
                let archived_files: Vec<&str> = stdout.lines()
                    .filter(|f| *f != "packages.json")
                    .collect();
                let mut deleted = Vec::new();
                for f in &archived_files {
                    let full = if f.starts_with('/') { PathBuf::from(f) } else { PathBuf::from("/").join(f) };
                    if !full.exists() {
                        deleted.push(format!("  deleted: {f}"));
                    }
                }
                if deleted.is_empty() {
                    changes.push(format!("files: {} archived, all present", archived_files.len()));
                } else {
                    changes.push("files:".into());
                    changes.extend(deleted);
                }
            }
        }
    }

    Ok(changes)
}

/// Compare a snapshot's package manifest against the current DB state.
/// Returns human-readable lines: +added, -removed, ~version-changed.
fn diff_packages(manifest: &PackageManifest) -> Result<Vec<String>, Box<dyn std::error::Error>> {
    let mut changes = Vec::new();

    // Build a map of (name, soil) → version from the snapshot.
    let mut snap_pkgs: HashMap<(String, String), String> = HashMap::new();
    for (soil, pkgs) in &manifest.soils {
        for p in pkgs {
            snap_pkgs.insert((p.name.clone(), soil.clone()), p.version.clone());
        }
    }

    // Build a map of (name, soil) → version from the current DB.
    let mut now_pkgs: HashMap<(String, String), String> = HashMap::new();
    if let Ok(conn) = crate::db::open() {
        let plants = crate::db::list_plants(&conn, None)?;
        for p in plants {
            now_pkgs.insert((p.name.clone(), p.soil.clone()), p.version);
        }
    }

    // Added since snapshot (in DB now but not in snapshot).
    for ((name, soil), ver) in &now_pkgs {
        if !snap_pkgs.contains_key(&(name.clone(), soil.clone())) {
            changes.push(format!("  + {name} {ver} [{soil}]"));
        }
    }

    // Removed since snapshot (in snapshot but not in DB now).
    for ((name, soil), ver) in &snap_pkgs {
        if !now_pkgs.contains_key(&(name.clone(), soil.clone())) {
            changes.push(format!("  - {name} {ver} [{soil}]"));
        }
    }

    // Version changed.
    for ((name, soil), snap_ver) in &snap_pkgs {
        if let Some(now_ver) = now_pkgs.get(&(name.clone(), soil.clone())) {
            if snap_ver != now_ver {
                changes.push(format!("  ~ {name} {snap_ver} → {now_ver} [{soil}]"));
            }
        }
    }

    // Sort for stable output.
    changes.sort();
    Ok(changes)
}

/// Toggle auto-snapshots on or off.
pub fn set_auto(enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = crate::config::load_config()?;
    config.snapshots.auto = enabled;
    crate::config::save_user_config(&config)?;
    Ok(())
}

/// Prune old auto-snapshots, keeping the `keep` most recent.
pub fn prune(keep: usize) -> Result<usize, Box<dyn std::error::Error>> {
    let all = list_snapshots()?;
    // Only prune auto-triggered snapshots. Manual snapshots are never pruned.
    let auto_snaps: Vec<&SnapshotMeta> = all.iter()
        .filter(|s| s.trigger == "auto")
        .collect();

    let mut removed = 0;
    if auto_snaps.len() > keep {
        // auto_snaps is sorted newest-first, so skip `keep` and remove the rest.
        for snap in auto_snaps.iter().skip(keep) {
            match self::remove(&snap.name) {
                Ok(()) => removed += 1,
                Err(e) => eprintln!("warning: could not prune '{}': {e}", snap.name),
            }
        }
    }
    Ok(removed)
}

/// Called by install/remove/upgrade before proceeding. Respects the config
/// auto-snapshot toggle and --no-snapshot flag.
pub fn auto_snapshot(operation: &str) -> Result<Option<SnapshotMeta>, Box<dyn std::error::Error>> {
    let config = crate::config::load_config()?;
    if !config.snapshots.auto {
        return Ok(None);
    }
    let meta = create(None, "auto", operation)?;

    // Auto-prune if configured.
    let _ = prune(config.snapshots.keep);

    Ok(Some(meta))
}
