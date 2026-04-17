// Adapter layer: finds the right adapter script for a soil's package manager
// and execs it with a controlled environment.
//
// Script lookup order:
//   1. /usr/share/petal/adapters/<manager>.sh  (system install)
//   2. ~/.local/share/petal/adapters/<manager>.sh  (user / auto-generated)
//
// If neither exists the script is auto-generated from the embedded templates
// in adapter::scripts.  Output parsing stays in Rust because each PM's output
// format is unique and not worth normalising in shell.

pub mod scripts;

use std::process::Command;
use crate::config::SoilDef;

pub struct Adapter<'a> {
    pub soil: &'a SoilDef,
    /// When true, set PETAL_YES=1 so adapter scripts pass --noconfirm/-y
    /// to the underlying PM. Only set when the user explicitly passes --yes.
    pub yes: bool,
}

pub struct SearchResult {
    pub name:        String,
    pub version:     Option<String>,
    pub description: Option<String>,
    pub soil:        String,
}

impl<'a> Adapter<'a> {
    pub fn new(soil: &'a SoilDef) -> Self {
        Self { soil, yes: false }
    }

    pub fn with_yes(soil: &'a SoilDef, yes: bool) -> Self {
        Self { soil, yes }
    }

    /// Search for packages matching `query` in this soil.
    pub fn search(&self, query: &str) -> Result<Vec<SearchResult>, Box<dyn std::error::Error>> {
        let script = scripts::ensure_adapter(&self.soil.manager)?;
        let output = self.exec(&script, &["search", query])?;

        // Some PMs (pacman, snap…) exit non-zero when the query has no results.
        // Treat that as empty rather than an error; only bail when stderr has content.
        if !output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stdout.trim().is_empty() && !stderr.trim().is_empty() {
                return Err(format!("[{}] search: {stderr}", self.soil.manager).into());
            }
            if stdout.trim().is_empty() {
                return Ok(Vec::new());
            }
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_search(&self.soil.manager, &stdout, &self.soil.name))
    }

    /// Install a package into this soil.
    /// Streams the package manager's output directly to the terminal.
    pub fn install(&self, package: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.run_action_streaming(&["install", package])
    }

    /// Remove a package from this soil.
    pub fn remove(&self, package: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.run_action_streaming(&["remove", package])
    }

    /// Refresh the PM's package database (pacman -Sy, apt-get update, etc.)
    /// without upgrading any packages.
    pub fn refresh(&self) -> Result<(), Box<dyn std::error::Error>> {
        self.run_action_streaming(&["refresh"])
    }

    /// Run the PM's full system update (refresh + upgrade).
    pub fn update(&self) -> Result<(), Box<dyn std::error::Error>> {
        self.run_action_streaming(&["update"])
    }

    /// Show detailed info about a package.
    pub fn info(&self, package: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.run_action_streaming(&["info", package])
    }

    /// Verify integrity of an installed package.
    pub fn verify(&self, package: &str) -> Result<(), Box<dyn std::error::Error>> {
        self.run_action_streaming(&["verify", package])
    }

    /// Query the list of packages that have updates available.
    /// Returns a set of package names.
    pub fn list_upgradable(&self) -> Result<std::collections::HashSet<String>, Box<dyn std::error::Error>> {
        let script = scripts::ensure_adapter(&self.soil.manager)?;
        let output = self.exec(&script, &["list-upgradable"])?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(stdout.lines()
            .map(|l| l.split_whitespace().next().unwrap_or(l).trim().to_string())
            .filter(|s| !s.is_empty())
            .collect())
    }

    /// Get total disk usage for this soil as a human-readable string.
    pub fn disk_usage(&self) -> Result<String, Box<dyn std::error::Error>> {
        let script = scripts::ensure_adapter(&self.soil.manager)?;
        let output = self.exec(&script, &["disk-usage"])?;
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(if stdout.is_empty() { "—".into() } else { stdout })
    }

    /// Query all installed packages from this soil (used by `petal sync`).
    pub fn list_installed(&self) -> Result<Vec<InstalledPackage>, Box<dyn std::error::Error>> {
        let script = scripts::ensure_adapter(&self.soil.manager)?;
        let output = self.exec(&script, &["list-installed"])?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(format!("[{}] list-installed: {stderr}", self.soil.manager).into());
        }

        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_installed(&self.soil.manager, &stdout))
    }

    /// Like `exec` but inherits stdin/stdout/stderr so the PM's output
    /// streams directly to the terminal (progress bars, prompts, etc.).
    fn run_action_streaming(&self, args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
        use crate::config::{SoilKind, ContainerRuntime};

        let script    = scripts::ensure_adapter(&self.soil.manager)?;
        let script_s  = script.to_str().ok_or("adapter script path is not valid UTF-8")?;
        let container = self.soil.resolved_container_name();
        let yes_val   = if self.yes { "1" } else { "0" };
        let petal_version = env!("CARGO_PKG_VERSION");

        let status = if self.soil.kind != SoilKind::Container {
            Command::new(&script)
                .env("PETAL_YES", yes_val)
                .env("PETAL_SELF_VERSION", petal_version)
                .args(args).status()?
        } else {
            let runtime = self.soil.container_runtime.clone().unwrap_or_default();
            ensure_container_running(&runtime, &container)?;
            match runtime {
                ContainerRuntime::Distrobox => Command::new("distrobox")
                    .env("PETAL_YES", yes_val)
                    .args(["enter", "--name", &container, "--"])
                    .arg(script_s).args(args).status()?,
                ContainerRuntime::Podman | ContainerRuntime::Docker => {
                    let engine = match runtime { ContainerRuntime::Podman => "podman", _ => "docker" };
                    let inside_path = format!("/tmp/petal-adapter-{}.sh", self.soil.manager);
                    copy_script_into_container(engine, &container, script_s, &inside_path)?;
                    Command::new(engine)
                        .args(["exec", "-it", "-e", &format!("PETAL_YES={yes_val}"),
                               &container, &inside_path])
                        .args(args).status()?
                }
            }
        };

        if !status.success() {
            return Err(format!(
                "[{}] action '{}' exited with {}",
                self.soil.manager, args[0], status
            ).into());
        }
        Ok(())
    }

    /// Execute the adapter script with the right context:
    ///   - Native / Flatpak / Nix → run directly on the host.
    ///   - Container → exec into the container via the configured runtime.
    ///
    /// For container soils, the container must already be running.
    /// Use `petal soil enable` to create and start it first.
    fn exec(
        &self,
        script: &std::path::Path,
        args: &[&str],
    ) -> Result<std::process::Output, Box<dyn std::error::Error>> {
        use crate::config::{SoilKind, ContainerRuntime};

        let yes_val = if self.yes { "1" } else { "0" };
        let petal_version = env!("CARGO_PKG_VERSION");

        if self.soil.kind != SoilKind::Container {
            return Ok(Command::new(script)
                .env("PETAL_YES", yes_val)
                .env("PETAL_SELF_VERSION", petal_version)
                .args(args).output()?);
        }

        let runtime   = self.soil.container_runtime.clone().unwrap_or_default();
        let container = self.soil.resolved_container_name();
        let script_s  = script.to_str().ok_or("adapter script path is not valid UTF-8")?;

        ensure_container_running(&runtime, &container)?;

        let output = match runtime {
            // Distrobox shares $HOME so the adapter script is visible inside.
            ContainerRuntime::Distrobox => Command::new("distrobox")
                .env("PETAL_YES", yes_val)
                .args(["enter", "--name", &container, "--no-tty", "--"])
                .arg(script_s).args(args)
                .output()?,
            // Podman/Docker: copy adapter script into container then exec it.
            ContainerRuntime::Podman | ContainerRuntime::Docker => {
                let engine = match runtime { ContainerRuntime::Podman => "podman", _ => "docker" };
                let inside_path = format!("/tmp/petal-adapter-{}.sh", self.soil.manager);
                copy_script_into_container(engine, &container, script_s, &inside_path)?;
                Command::new(engine)
                    .args(["exec", "-i", "-e", &format!("PETAL_YES={yes_val}"),
                           &container, &inside_path])
                    .args(args)
                    .output()?
            }
        };
        Ok(output)
    }
}

// ── Container helpers ─────────────────────────────────────────────────────────

/// Copy a host-side script into a running container so it can be exec'd.
/// Uses `podman cp` / `docker cp`, then makes it executable.
fn copy_script_into_container(
    engine: &str,
    container: &str,
    host_path: &str,
    container_path: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let cp = Command::new(engine)
        .args(["cp", host_path, &format!("{container}:{container_path}")])
        .output()?;
    if !cp.status.success() {
        return Err(format!("{engine} cp failed: {}", String::from_utf8_lossy(&cp.stderr)).into());
    }
    // Make executable inside the container.
    Command::new(engine)
        .args(["exec", container, "chmod", "+x", container_path])
        .output()?;
    Ok(())
}

// ── Container lifecycle helpers ───────────────────────────────────────────────

/// Check whether the named container is running; start it if it is stopped.
/// Returns an error if the container does not exist at all.
fn ensure_container_running(
    runtime: &crate::config::ContainerRuntime,
    container: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::config::ContainerRuntime;

    match runtime {
        ContainerRuntime::Distrobox => {
            // `distrobox list` shows running boxes; `distrobox enter --no-tty`
            // will auto-start a stopped box, but hangs if the box doesn't exist.
            // Check existence first via the underlying podman container name.
            let out = Command::new("distrobox")
                .args(["list", "--no-color"])
                .output()?;
            let stdout = String::from_utf8_lossy(&out.stdout);
            if !stdout.contains(container) {
                return Err(format!(
                    "distrobox container '{container}' does not exist.\n\
                     Run `petal soil enable <name>` to create it."
                ).into());
            }
            // Container exists — distrobox enter will start it if stopped.
            Ok(())
        }
        ContainerRuntime::Podman => {
            let out = Command::new("podman")
                .args(["inspect", "--format", "{{.State.Status}}", container])
                .output()?;
            if !out.status.success() {
                return Err(format!(
                    "podman container '{container}' does not exist.\n\
                     Run `petal soil enable <name>` to create it."
                ).into());
            }
            let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if state != "running" {
                Command::new("podman").args(["start", container]).status()?;
            }
            Ok(())
        }
        ContainerRuntime::Docker => {
            let out = Command::new("docker")
                .args(["inspect", "--format", "{{.State.Status}}", container])
                .output()?;
            if !out.status.success() {
                return Err(format!(
                    "docker container '{container}' does not exist.\n\
                     Run `petal soil enable <name>` to create it."
                ).into());
            }
            let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if state != "running" {
                Command::new("docker").args(["start", container]).status()?;
            }
            Ok(())
        }
    }
}

// ── Installed package (returned by list_installed) ────────────────────────────

/// A package record as returned by `list-installed`.
/// (name, version, description, explicit)
pub struct InstalledPackage {
    pub name:        String,
    pub version:     String,
    pub description: Option<String>,
    pub explicit:    bool,
}

// ── Search output parsers ─────────────────────────────────────────────────────

fn parse_search(manager: &str, output: &str, soil_name: &str) -> Vec<SearchResult> {
    match manager {
        "pacman"     => search_pacman(output, soil_name),
        "yay"        => search_pacman(output, soil_name),
        "apt"        => search_apt(output, soil_name),
        "dnf"        => search_dnf(output, soil_name),
        "snap"       => search_snap(output, soil_name),
        "flatpak"    => search_flatpak(output, soil_name),
        "xbps"       => search_xbps(output, soil_name),
        "petal-self" => search_petal_self(output, soil_name),
        _            => search_one_per_line(output, soil_name),
    }
}

// pacman -Ss:
//   core/bash 5.2.026-2 [installed]
//       The GNU Bourne Again shell
fn search_pacman(output: &str, soil: &str) -> Vec<SearchResult> {
    let mut results = Vec::new();
    let mut lines = output.lines().peekable();
    while let Some(line) = lines.next() {
        if line.starts_with(' ') || line.is_empty() { continue; }
        if let Some(slash) = line.find('/') {
            let rest = &line[slash + 1..];
            let mut iter = rest.splitn(2, ' ');
            let name    = iter.next().unwrap_or("").to_string();
            let version = iter.next()
                .map(|v| v.split_whitespace().next().unwrap_or(v).to_string());
            let description = lines.peek()
                .filter(|l| l.starts_with("    "))
                .map(|l| l.trim().to_string());
            if description.is_some() { lines.next(); }
            if !name.is_empty() {
                results.push(SearchResult { name, version, description, soil: soil.to_string() });
            }
        }
    }
    results
}

// apt-cache search: "name - description"
fn search_apt(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines().filter_map(|line| {
        let (name, desc) = line.split_once(" - ")?;
        Some(SearchResult {
            name:        name.trim().to_string(),
            version:     None,
            description: Some(desc.trim().to_string()),
            soil:        soil.to_string(),
        })
    }).collect()
}

// dnf search: dnf4 uses "name.arch : description", dnf5 uses " name.arch\tdescription"
fn search_dnf(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines().filter_map(|line| {
        // Try dnf4 format first: "name.arch : description"
        if let Some((name_arch, desc)) = line.split_once(" : ") {
            let name = name_arch.split('.').next().unwrap_or(name_arch).trim().to_string();
            if !name.is_empty() {
                return Some(SearchResult {
                    name, version: None,
                    description: Some(desc.trim().to_string()),
                    soil: soil.to_string(),
                });
            }
        }
        // dnf5 format: " name.arch\tdescription" (leading space, tab separator)
        let trimmed = line.trim();
        if let Some((name_arch, desc)) = trimmed.split_once('\t') {
            let name = name_arch.split('.').next().unwrap_or(name_arch).trim().to_string();
            if !name.is_empty() && !name.contains(' ') {
                return Some(SearchResult {
                    name, version: None,
                    description: Some(desc.trim().to_string()),
                    soil: soil.to_string(),
                });
            }
        }
        None
    }).collect()
}

// snap find: "Name  Version  Publisher  Notes  Summary" (whitespace-aligned)
fn search_snap(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines().skip(1).filter_map(|line| {
        let mut cols = line.split_whitespace();
        let name       = cols.next()?.to_string();
        let version    = cols.next()?.to_string();
        let _publisher = cols.next();
        let _notes     = cols.next();
        let description: String = cols.collect::<Vec<_>>().join(" ");
        Some(SearchResult {
            name,
            version:     Some(version),
            description: if description.is_empty() { None } else { Some(description) },
            soil:        soil.to_string(),
        })
    }).collect()
}

// flatpak search: tab-separated "Name\tDescription\tApplication ID\tVersion\tBranch\tRemotes"
fn search_flatpak(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines().skip(1).filter_map(|line| {
        let mut cols = line.splitn(6, '\t');
        let name        = cols.next()?.trim().to_string();
        if name.is_empty() { return None; }
        let description = cols.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let _app_id     = cols.next();
        let version     = cols.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        Some(SearchResult { name, version, description, soil: soil.to_string() })
    }).collect()
}

// xbps-query -Rs: "[-*] name-version description"
fn search_xbps(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines().filter_map(|line| {
        // Skip status prefix: "[-] " or "[*] "
        let rest = if line.starts_with('[') {
            line.get(4..)?.trim_start()
        } else {
            line.trim()
        };
        let (pkg, desc) = rest.split_once(|c: char| c.is_whitespace())
            .map(|(a, b)| (a.trim(), Some(b.trim().to_string())))
            .unwrap_or((rest, None));
        let (name, version) = rsplit_version(pkg);
        if name.is_empty() { return None; }
        Some(SearchResult {
            name:        name.to_string(),
            version:     if version.is_empty() { None } else { Some(version.to_string()) },
            description: desc,
            soil:        soil.to_string(),
        })
    }).collect()
}

// petal-self search: "petal VERSION — description"
fn search_petal_self(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines().filter_map(|line| {
        let line = line.trim();
        if line.is_empty() { return None; }
        // Format: "petal 1.0.0 — Distro-agnostic ..."
        let mut parts = line.splitn(2, ' ');
        let name = parts.next()?.to_string();
        let rest = parts.next().unwrap_or("");
        let (version, description) = if let Some((v, d)) = rest.split_once(" — ") {
            (Some(v.trim().to_string()), Some(d.trim().to_string()))
        } else {
            (Some(rest.trim().to_string()), None)
        };
        Some(SearchResult {
            name,
            version,
            description,
            soil: soil.to_string(),
        })
    }).collect()
}

// Generic: one package name per non-comment line.
fn search_one_per_line(output: &str, soil: &str) -> Vec<SearchResult> {
    output.lines()
        .filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .map(|line| SearchResult {
            name:        line.trim().to_string(),
            version:     None,
            description: None,
            soil:        soil.to_string(),
        })
        .collect()
}

// ── list-installed output parsers ─────────────────────────────────────────────

fn parse_installed(manager: &str, output: &str) -> Vec<InstalledPackage> {
    match manager {
        "pacman"     => installed_pacman(output),
        "yay"        => installed_pacman(output),
        "apt"        => installed_dpkg(output),
        "dnf"        => installed_dnf(output),
        "zypper"     => installed_zypper(output),
        "apk"        => installed_apk(output),
        "xbps"       => installed_xbps(output),
        "snap"       => installed_snap(output),
        "flatpak"    => installed_flatpak(output),
        // petal-self emits dpkg-compatible format: "name\tversion\tdescription"
        "petal-self" => installed_dpkg(output),
        _            => installed_generic(output),
    }
}

// pacman -Q: "name version\n"
fn installed_pacman(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        let mut parts = line.splitn(2, ' ');
        let name    = parts.next()?.trim().to_string();
        let version = parts.next()?.trim().to_string();
        if name.is_empty() { return None; }
        Some(InstalledPackage { name, version, description: None, explicit: true })
    }).collect()
}

// dpkg-query -W -f='${Package}\t${Version}\t${binary:Summary}\n'
fn installed_dpkg(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        let mut cols = line.splitn(3, '\t');
        let name    = cols.next()?.trim().to_string();
        let version = cols.next()?.trim().to_string();
        let desc    = cols.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if name.is_empty() { return None; }
        Some(InstalledPackage { name, version, description: desc, explicit: true })
    }).collect()
}

// dnf list-installed now uses rpm: "name\tversion-release\tsummary"
fn installed_dnf(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        let mut cols = line.splitn(3, '\t');
        let name    = cols.next()?.trim().to_string();
        let version = cols.next()?.trim().to_string();
        let desc    = cols.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if name.is_empty() { return None; }
        Some(InstalledPackage { name, version, description: desc, explicit: true })
    }).collect()
}

// zypper packages --installed-only: table rows "| i | name | kind | version | arch | repo |"
fn installed_zypper(output: &str) -> Vec<InstalledPackage> {
    output.lines()
        .filter(|l| l.starts_with("| i"))
        .filter_map(|line| {
            let cols: Vec<&str> = line.split('|').map(str::trim).collect();
            if cols.len() < 6 { return None; }
            let name    = cols[2].to_string();
            let version = cols[4].to_string();
            if name.is_empty() { return None; }
            Some(InstalledPackage { name, version, description: None, explicit: true })
        }).collect()
}

// apk info -v: "package-name-version description\n"
fn installed_apk(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        let (pkg, desc) = line.split_once(' ')
            .map(|(a, b)| (a, Some(b.trim().to_string())))
            .unwrap_or((line, None));
        let (name, version) = rsplit_version(pkg);
        if name.is_empty() || version.is_empty() { return None; }
        Some(InstalledPackage { name: name.to_string(), version: version.to_string(), description: desc, explicit: true })
    }).collect()
}

// xbps-query -l: "ii name-version   description"
// The status prefix is two chars (e.g. "ii", "uu") followed by a space.
fn installed_xbps(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        // Skip the two-char status prefix and whitespace: "ii acl-2.3.1_1   desc"
        let rest = if line.len() > 2 && line.as_bytes()[2] == b' ' {
            line[3..].trim_start()
        } else {
            line.trim()
        };
        let (pkg, desc) = rest.split_once(|c: char| c.is_whitespace())
            .map(|(a, b)| (a.trim(), Some(b.trim().to_string())))
            .unwrap_or((rest, None));
        let (name, version) = rsplit_version(pkg);
        if name.is_empty() || version.is_empty() { return None; }
        Some(InstalledPackage { name: name.to_string(), version: version.to_string(), description: desc, explicit: true })
    }).collect()
}

// snap list: "Name  Version  Rev  Tracking  Publisher  Notes" (whitespace-aligned)
fn installed_snap(output: &str) -> Vec<InstalledPackage> {
    output.lines().skip(1).filter_map(|line| {
        let mut cols = line.split_whitespace();
        let name    = cols.next()?.to_string();
        let version = cols.next()?.to_string();
        if name.is_empty() { return None; }
        Some(InstalledPackage { name, version, description: None, explicit: true })
    }).collect()
}

// flatpak list --columns=application,version,name (tab-separated)
fn installed_flatpak(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        let mut cols = line.splitn(3, '\t');
        let app_id  = cols.next()?.trim().to_string();
        let version = cols.next()?.trim().to_string();
        let name    = cols.next().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        if app_id.is_empty() { return None; }
        Some(InstalledPackage { name: app_id, version, description: name, explicit: true })
    }).collect()
}

// Generic "name version" fallback
fn installed_generic(output: &str) -> Vec<InstalledPackage> {
    output.lines().filter_map(|line| {
        let mut parts = line.split_whitespace();
        let name    = parts.next()?.to_string();
        let version = parts.next().unwrap_or("unknown").to_string();
        Some(InstalledPackage { name, version, description: None, explicit: true })
    }).collect()
}

// ── Shared util ───────────────────────────────────────────────────────────────

/// Split "name-1.2.3" → ("name", "1.2.3") at the last hyphen where the
/// right side starts with a digit.
fn rsplit_version(s: &str) -> (&str, &str) {
    for (i, _) in s.char_indices().rev() {
        if s.as_bytes().get(i) == Some(&b'-') {
            let ver = &s[i + 1..];
            if ver.starts_with(|c: char| c.is_ascii_digit()) {
                return (&s[..i], ver);
            }
        }
    }
    (s, "")
}

// ── Parallel metadata fetching ────────────────────────────────────────────────

/// Per-soil metadata collected in parallel.
pub struct SoilMeta {
    pub name:       String,
    pub upgradable: std::collections::HashSet<String>,
    pub disk_size:  String,
}

/// Fetch upgradable lists and disk sizes for all soils in parallel using
/// `std::thread::scope`. Container soils get their size from podman/docker
/// instead of the PM's disk-usage action.
pub fn fetch_soil_metadata(soil_defs: &[crate::config::SoilDef]) -> Vec<SoilMeta> {
    std::thread::scope(|scope| {
        let handles: Vec<_> = soil_defs.iter().map(|def| {
            scope.spawn(move || {
                let adapter = Adapter::new(def);
                let upgradable = adapter.list_upgradable().unwrap_or_default();
                let disk_size = if def.kind == crate::config::SoilKind::Container {
                    query_container_size_by_name(&def.resolved_container_name())
                        .unwrap_or_else(|| "—".into())
                } else {
                    adapter.disk_usage().unwrap_or_else(|_| "—".into())
                };
                SoilMeta { name: def.name.clone(), upgradable, disk_size }
            })
        }).collect();

        handles.into_iter().filter_map(|h| h.join().ok()).collect()
    })
}

/// Get a container's total size from podman or docker.
fn query_container_size_by_name(container_name: &str) -> Option<String> {
    for engine in ["podman", "docker"] {
        let out = Command::new(engine)
            .args(["ps", "-a", "--size", "--format", "{{.Names}}\t{{.Size}}", "--no-trunc"])
            .output().ok()?;
        if !out.status.success() { continue; }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            if let Some((name, size)) = line.split_once('\t') {
                if name.trim() == container_name {
                    // Trim verbose output like "669MB (virtual 830MB)" → "669MB"
                    return Some(size.split_whitespace().next().unwrap_or(size).trim().to_string());
                }
            }
        }
    }
    None
}
