use serde::{Deserialize, Serialize};
use std::path::PathBuf;

// ── Main config ───────────────────────────────────────────────────────────────

/// Main petal config — loaded from /etc/petal/petal.toml, merged with
/// ~/.config/petal/petal.toml (user values win).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct PetalConfig {
    /// Ordered list of enabled soils — position = priority, first wins in waterfall.
    #[serde(default)]
    pub soils: Vec<String>,
    #[serde(default)]
    pub snapshots: SnapshotConfig,
}

impl Default for PetalConfig {
    fn default() -> Self {
        Self { soils: Vec::new(), snapshots: SnapshotConfig::default() }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SnapshotConfig {
    /// Automatically snapshot before install/remove/update.
    #[serde(default = "default_true")]
    pub auto: bool,
    /// Number of auto-snapshots to retain before pruning (0 = unlimited).
    #[serde(default = "default_keep")]
    pub keep: usize,
}

impl Default for SnapshotConfig {
    fn default() -> Self {
        Self { auto: true, keep: 10 }
    }
}

fn default_true() -> bool { true }
fn default_keep() -> usize { 10 }

// ── Soil definition ───────────────────────────────────────────────────────────

/// Definition of a single soil.
///
/// Loaded from:
///   /etc/petal/soils.d/<name>.toml          (system)
///   ~/.config/petal/soils.d/<name>.toml     (user, takes precedence)
///
/// Container-soil template examples live in:
///   ~/.config/petal/soils.d/examples/<name>.toml
/// They are not loaded automatically — copy to the parent dir to activate.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SoilDef {
    /// Unique identifier — must match the filename stem.
    pub name: String,

    /// How the soil is backed.
    #[serde(rename = "type")]
    pub kind: SoilKind,

    /// OCI image URI.  Required when `type = "container"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,

    /// Package manager name — maps to `/usr/share/petal/adapters/<manager>.sh`
    /// or `~/.local/share/petal/adapters/<manager>.sh`.
    pub manager: String,

    /// Trust level — controls what operations need extra confirmation.
    pub trust: TrustLevel,

    /// Container storage backend.  `overlay` is the default and works everywhere.
    #[serde(default)]
    pub storage_driver: StorageDriver,

    /// Which container runtime to use.  Only relevant when `type = "container"`.
    /// Defaults to `podman` when not set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_runtime: Option<ContainerRuntime>,

    /// Name of the running container instance.
    /// Defaults to `petal-<name>` when not set.
    /// For distrobox soils this is the distrobox name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub container_name: Option<String>,
}

impl SoilDef {
    /// Resolved container instance name (falls back to "petal-<name>").
    pub fn resolved_container_name(&self) -> String {
        self.container_name
            .clone()
            .unwrap_or_else(|| format!("petal-{}", self.name))
    }
}

// ── Soil kind ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum SoilKind {
    /// Runs directly on the host using the distro's native package manager.
    Native,
    /// Runs inside a rootless container (Podman / Docker / Distrobox).
    Container,
    /// Managed by the Flatpak runtime.
    Flatpak,
    /// Managed by the Nix package manager.
    Nix,
}

// ── Container runtime ─────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ContainerRuntime {
    /// Distrobox — wraps Podman/Docker with automatic host integration
    /// ($HOME, X11, Wayland, audio, USB). `distrobox-export` maps directly
    /// to petal's graft concept. Recommended default.
    #[default]
    Distrobox,
    /// Rootless Podman — lower-level, no automatic host integration.
    /// Use when distrobox is not available or for headless/server soils.
    Podman,
    /// Docker daemon — use when Podman is not available.
    Docker,
}

// ── Trust level ───────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum TrustLevel {
    /// Native / AUR soils: full integration, no extra prompts.
    High,
    /// Flatpak / container distros: grafting allowed, no host service access.
    Medium,
    /// Unknown / untrusted: fenced by default, no grafting without `--force`.
    Low,
}

// ── Storage driver ────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Serialize, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum StorageDriver {
    /// Works everywhere, no filesystem requirements.
    #[default]
    Overlay,
    /// Use btrfs subvolumes for copy-on-write efficiency.
    Btrfs,
    /// Use ZFS datasets.
    Zfs,
}

// ── Fence manifest ────────────────────────────────────────────────────────────

/// Fence permission manifest — stored at `~/.config/petal/fences/<app>.toml`.
///
/// A fenced app references an enabled soil by name. The soil provides the
/// image, runtime, adapter, and package manager — fence just adds a
/// permission layer on top.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FenceManifest {
    pub name:  String,
    /// Name of the enabled soil this fence is based on (e.g. "ubuntu", "fedora").
    pub soil:  String,
    pub graft: bool,
    #[serde(default)]
    pub permissions: FencePermissions,
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct FencePermissions {
    /// "full" | "local" | "none"
    #[serde(default = "default_none_str")]
    pub network: String,
    /// "wayland" | "x11" | "both" | "none"
    #[serde(default = "default_none_str")]
    pub display: String,
    #[serde(default)]
    pub audio:   bool,
    #[serde(default)]
    pub camera:  bool,
    #[serde(default)]
    pub gpu:     bool,
    /// "session" | "system" | "both" | "none"
    #[serde(default = "default_none_str")]
    pub dbus:    String,
    #[serde(default)]
    pub ipc:     bool,
    #[serde(default)]
    pub usb:     bool,
    #[serde(default)]
    pub tmp:     bool,
    #[serde(default)]
    pub mounts:  Vec<FenceMount>,
    #[serde(default)]
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FenceMount {
    pub path: String,
    /// "ro" | "rw"
    pub mode: String,
}

fn default_none_str() -> String { "none".to_string() }

// ── Path helpers ──────────────────────────────────────────────────────────────

pub fn system_config_path() -> PathBuf { PathBuf::from("/etc/petal/petal.toml") }
pub fn user_config_path()   -> PathBuf { xdg_config_home().join("petal/petal.toml") }

/// System-wide soil definitions directory.
pub fn system_soils_dir() -> PathBuf { PathBuf::from("/etc/petal/soils.d") }

/// User soil definitions directory (takes precedence over system dir).
pub fn user_soils_dir() -> PathBuf { xdg_config_home().join("petal/soils.d") }

/// Directory for container soil template files (not auto-loaded).
pub fn user_soils_examples_dir() -> PathBuf { user_soils_dir().join("examples") }

pub fn fence_manifests_dir() -> PathBuf { xdg_config_home().join("petal/fences") }

fn xdg_config_home() -> PathBuf {
    std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").expect("HOME not set");
            PathBuf::from(home).join(".config")
        })
}

// ── Config loading ────────────────────────────────────────────────────────────

/// Load and merge system + user config.
/// If no config files exist, auto-populates soils from detected package managers.
pub fn load_config() -> Result<PetalConfig, Box<dyn std::error::Error>> {
    let sys: Option<PetalConfig>  = read_toml_opt(&system_config_path())?;
    let user: Option<PetalConfig> = read_toml_opt(&user_config_path())?;

    let mut config = match (sys, user) {
        (None, None)         => PetalConfig::default(),
        (Some(s), None)      => s,
        (None, Some(u))      => u,
        (Some(base), Some(u)) => PetalConfig {
            soils:     if u.soils.is_empty() { base.soils } else { u.soils },
            snapshots: u.snapshots,
        },
    };

    if config.soils.is_empty() {
        let detected = crate::soil::detect_all();
        config.soils = detected.iter().map(|pm| pm.soil_name().to_string()).collect();
    }

    // Migrate: keep=0 was a bug from the old derived Default.
    if config.snapshots.keep == 0 {
        config.snapshots.keep = 10;
    }

    // Migrate: petal always gets a soil of its own for self-updates.
    // Prepend if missing (existing configs pre-date the petal soil).
    if !config.soils.iter().any(|s| s == "petal") {
        config.soils.insert(0, "petal".to_string());
        // Persist so the user sees it in their config and can reorder or
        // remove if they really don't want self-update.
        let _ = save_user_config(&config);
    }

    Ok(config)
}

/// Read all active SoilDef files.
/// User dir is checked first per soil name; system dir is the fallback.
pub fn load_soil_defs() -> Result<Vec<SoilDef>, Box<dyn std::error::Error>> {
    let mut defs: Vec<SoilDef> = Vec::new();
    let mut seen = std::collections::HashSet::<String>::new();

    for dir in [user_soils_dir(), system_soils_dir()] {
        if !dir.exists() { continue; }
        let mut entries: Vec<_> = std::fs::read_dir(&dir)?
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("toml"))
            .collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            match read_toml::<SoilDef>(&entry.path()) {
                Ok(def) if seen.insert(def.name.clone()) => defs.push(def),
                Ok(_)  => {} // already loaded from user dir
                Err(e) => eprintln!("warning: {}: {e}", entry.path().display()),
            }
        }
    }

    Ok(defs)
}

/// Resolve active soils for a config, synthesising from built-in knowledge
/// when no definition file exists.
pub fn resolve_soils(config: &PetalConfig) -> Result<Vec<SoilDef>, Box<dyn std::error::Error>> {
    let file_defs = load_soil_defs()?;
    let mut resolved = Vec::new();

    for soil_name in &config.soils {
        if let Some(def) = file_defs.iter().find(|d| &d.name == soil_name) {
            resolved.push(def.clone());
        } else if let Some(pm) = crate::soil::NativePm::from_name(soil_name) {
            resolved.push(pm.to_soil_def());
        } else {
            eprintln!("warning: soil '{soil_name}' has no definition, skipping");
        }
    }

    Ok(resolved)
}

pub fn save_user_config(config: &PetalConfig) -> Result<(), Box<dyn std::error::Error>> {
    let path = user_config_path();
    if let Some(parent) = path.parent() { std::fs::create_dir_all(parent)?; }
    std::fs::write(&path, toml::to_string_pretty(config)?)?;
    Ok(())
}

pub fn generate_default_config() -> PetalConfig {
    let detected = crate::soil::detect_all();
    PetalConfig {
        soils:     detected.iter().map(|pm| pm.soil_name().to_string()).collect(),
        snapshots: SnapshotConfig::default(),
    }
}

// ── Serialisation helpers ─────────────────────────────────────────────────────

fn read_toml<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Result<T, Box<dyn std::error::Error>> {
    Ok(toml::from_str(&std::fs::read_to_string(path)?)?)
}

fn read_toml_opt<T: serde::de::DeserializeOwned>(path: &std::path::Path) -> Result<Option<T>, Box<dyn std::error::Error>> {
    if !path.exists() { return Ok(None); }
    Ok(Some(read_toml(path)?))
}
