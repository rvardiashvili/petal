use std::process::Command;
use clap::{Args as ClapArgs, Subcommand};
use crate::config::{
    SoilDef, SoilKind, TrustLevel, ContainerRuntime,
    load_config, save_user_config, load_soil_defs,
    user_soils_dir, user_soils_examples_dir,
};
use crate::soil::{NativePm, binary_in_path};

#[derive(ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub command: SoilCommands,
}

#[derive(Subcommand)]
pub enum SoilCommands {
    /// Initialize a soil — pulls the container image (container soils) and
    /// registers the soil in petal.toml
    Enable { name: String },
    /// Remove a soil from petal.toml (does not destroy the container)
    Disable { name: String },
    /// List active soils, their type, trust level, and container status
    List,
    /// Save current state of a soil container
    Snapshot { name: String },
    /// Restore a soil to a previous snapshot
    Rollback { name: String, snapshot: Option<String> },
    /// Set trust level for a soil (high, medium, low)
    Trust { name: String, level: String },
    /// Destroy a soil container and remove it from petal.toml
    Rm { name: String },
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        SoilCommands::Enable   { name }           => enable(&name),
        SoilCommands::Disable  { name }           => disable(&name),
        SoilCommands::List                        => list(),
        SoilCommands::Trust    { name, level }    => trust(&name, &level),
        SoilCommands::Rm       { name }           => rm(&name),
        SoilCommands::Snapshot { name }           => { todo!("soil snapshot {name}") }
        SoilCommands::Rollback { name, snapshot } => { todo!("soil rollback {name} {snapshot:?}") }
    }
}

// ── enable ────────────────────────────────────────────────────────────────────

fn enable(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = load_config()?;

    if config.soils.contains(&name.to_string()) {
        println!("soil '{name}' is already enabled");
        return Ok(());
    }

    // Resolve the soil definition from: active soils.d → examples → built-in.
    let def = resolve_def(name)?;

    // For container soils, create the container.
    // For native soils, verify the PM binary is actually installed.
    if def.kind == SoilKind::Container {
        create_container(&def)?;
    } else {
        // Check that the package manager binary exists in PATH.
        let binary = NativePm::from_name(&def.manager)
            .map(|pm| pm.binary())
            .unwrap_or(&def.manager);
        if !binary_in_path(binary) {
            return Err(format!(
                "package manager '{}' (binary: '{}') is not installed on this system.\n\
                 Native soils require the PM binary in PATH.\n\
                 If you want to use {} packages via a container, try:\n  \
                 petal soil enable <container-name>   (check soils.d/examples/)",
                def.manager, binary, def.manager
            ).into());
        }
        println!("enabling native soil '{name}'");
    }

    // Persist the soil def to the user soils dir if it's not already there.
    ensure_def_active(&def)?;

    // Add to the active soils list.
    config.soils.push(name.to_string());
    save_user_config(&config)?;

    println!("✓ soil '{name}' enabled — run `petal sync --soil {name}` to import installed packages");
    Ok(())
}

/// Find a SoilDef for `name` in this order:
///   1. Already in active soils.d (user or system)
///   2. In ~/.config/petal/soils.d/examples/
///   3. Built-in NativePm knowledge
fn resolve_def(name: &str) -> Result<SoilDef, Box<dyn std::error::Error>> {
    // Active definition files.
    let active = load_soil_defs()?;
    if let Some(def) = active.into_iter().find(|d| d.name == name) {
        return Ok(def);
    }

    // Container template examples.
    let example = user_soils_examples_dir().join(format!("{name}.toml"));
    if example.exists() {
        let content = std::fs::read_to_string(&example)?;
        // Strip leading comment lines so toml parses cleanly.
        let toml_body: String = content.lines()
            .filter(|l| !l.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(toml::from_str(&toml_body)?);
    }

    // Built-in native PM knowledge.
    if let Some(pm) = NativePm::from_name(name) {
        return Ok(pm.to_soil_def());
    }

    Err(format!(
        "no definition found for '{name}'.\n\
         Check ~/.config/petal/soils.d/examples/ for available container templates,\n\
         or create ~/.config/petal/soils.d/{name}.toml manually."
    ).into())
}

/// Write the soil definition to the user soils dir so it is loaded on future runs.
fn ensure_def_active(def: &SoilDef) -> Result<(), Box<dyn std::error::Error>> {
    let dir  = user_soils_dir();
    let path = dir.join(format!("{}.toml", def.name));
    if path.exists() { return Ok(()); }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&path, toml::to_string_pretty(def)?)?;
    Ok(())
}

/// Initialise a container soil using the configured runtime.
fn create_container(def: &SoilDef) -> Result<(), Box<dyn std::error::Error>> {
    let image     = def.image.as_deref().ok_or("container soil has no image")?;
    let runtime   = def.container_runtime.clone().unwrap_or_default();
    let container = def.resolved_container_name();

    println!("creating container '{}' from {} via {:?} ...", container, image, runtime);

    match runtime {
        ContainerRuntime::Distrobox => {
            // distrobox create exits 0 even if the box already exists.
            let status = Command::new("distrobox")
                .args(["create", "--name", &container, "--image", image, "--yes"])
                .status()?;
            if !status.success() {
                return Err(format!("distrobox create failed for '{container}'").into());
            }
        }
        ContainerRuntime::Podman => {
            let pull = Command::new("podman").args(["pull", image]).status()?;
            if !pull.success() {
                return Err(format!("podman pull failed for '{image}'").into());
            }
            let create = Command::new("podman")
                .args(["create", "--name", &container, image])
                .status()?;
            if !create.success() {
                return Err(format!("podman create failed for '{container}'").into());
            }
        }
        ContainerRuntime::Docker => {
            let pull = Command::new("docker").args(["pull", image]).status()?;
            if !pull.success() {
                return Err(format!("docker pull failed for '{image}'").into());
            }
            let create = Command::new("docker")
                .args(["create", "--name", &container, image])
                .status()?;
            if !create.success() {
                return Err(format!("docker create failed for '{container}'").into());
            }
        }
    }

    println!("container '{container}' ready");

    // Bootstrap step for container soils that need extra setup beyond the base image.
    post_create_bootstrap(def, &container)?;

    Ok(())
}

/// After the container is created, run per-manager bootstrap.
/// Currently: yay (install base-devel + yay from AUR).
fn post_create_bootstrap(def: &SoilDef, container: &str) -> Result<(), Box<dyn std::error::Error>> {
    match def.manager.as_str() {
        "yay" => bootstrap_yay(def, container)?,
        _     => {}
    }
    Ok(())
}

/// Install yay inside an arch-based container.
/// yay lives on the AUR and must be built from source with makepkg,
/// which requires a non-root user + base-devel + git.
fn bootstrap_yay(def: &SoilDef, container: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!("==> bootstrapping yay inside '{container}' (this takes a minute)");
    let runtime = def.container_runtime.clone().unwrap_or_default();

    // Shell script: run as the distrobox user (which is the host user).
    // makepkg refuses to run as root, so we rely on distrobox sharing $USER.
    let script = r#"
set -e
# Make sure base-devel and git are installed (pacman runs as root in distrobox via sudo).
if ! command -v makepkg >/dev/null 2>&1; then
    sudo pacman -Sy --needed --noconfirm base-devel git
fi
if command -v yay >/dev/null 2>&1; then
    echo "yay already installed: $(yay --version | head -1)"
    exit 0
fi
# Build yay from AUR.
tmp=$(mktemp -d)
git clone --depth 1 https://aur.archlinux.org/yay.git "$tmp/yay"
cd "$tmp/yay"
makepkg -si --noconfirm
rm -rf "$tmp"
yay --version | head -1
"#;

    let status = match runtime {
        ContainerRuntime::Distrobox => Command::new("distrobox")
            .args(["enter", "--name", container, "--"])
            .args(["bash", "-c", script])
            .status()?,
        ContainerRuntime::Podman => Command::new("podman")
            .args(["exec", "-it", container, "bash", "-c", script])
            .status()?,
        ContainerRuntime::Docker => Command::new("docker")
            .args(["exec", "-it", container, "bash", "-c", script])
            .status()?,
    };

    if !status.success() {
        return Err(format!("yay bootstrap failed for '{container}'\n\
             you can retry manually: petal stem {} bash", def.name).into());
    }
    println!("yay ready");
    Ok(())
}

// ── disable ───────────────────────────────────────────────────────────────────

fn disable(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = load_config()?;
    if !config.soils.contains(&name.to_string()) {
        return Err(format!("soil '{name}' is not enabled").into());
    }
    config.soils.retain(|s| s != name);
    save_user_config(&config)?;
    println!("soil '{name}' disabled (container not destroyed — use `petal soil rm` to remove it)");
    Ok(())
}

// ── list ──────────────────────────────────────────────────────────────────────

fn list() -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let defs   = load_soil_defs()?;

    if config.soils.is_empty() {
        println!("no soils enabled — run `petal soil enable <name>`");
        return Ok(());
    }

    // Resolve all soil defs for the active list.
    let resolved: Vec<crate::config::SoilDef> = config.soils.iter()
        .filter_map(|name| {
            defs.iter().find(|d| &d.name == name).cloned()
                .or_else(|| NativePm::from_name(name).map(|pm| pm.to_soil_def()))
        })
        .collect();

    // Fetch upgradable + disk sizes for all soils in parallel.
    let metas = crate::adapter::fetch_soil_metadata(&resolved);
    let conn = crate::db::open().ok();

    println!("{:<14} {:<11} {:<9} {:<8} {:>5} {:>4} {:>10}  {}",
        "NAME", "TYPE", "MANAGER", "TRUST", "PKGS", "UPG", "SIZE", "CONTAINER");
    println!("{}", "─".repeat(90));

    for def in &resolved {
        let kind_str  = format!("{:?}", def.kind).to_lowercase();
        let trust_str = format!("{:?}", def.trust).to_lowercase();

        let pkg_count = conn.as_ref()
            .and_then(|c| crate::db::count_plants(c, &def.name).ok())
            .unwrap_or(0);

        let meta = metas.iter().find(|m| m.name == def.name);
        let upg_count = meta.map(|m| m.upgradable.len()).unwrap_or(0);
        let size = meta.map(|m| m.disk_size.as_str()).unwrap_or("—");

        let container_info = match def.kind {
            SoilKind::Container => {
                let runtime = def.container_runtime.clone().unwrap_or_default();
                format!("{:?}/{}", runtime, def.resolved_container_name()).to_lowercase()
            }
            _ => "—".to_string(),
        };

        let upg_str = if upg_count > 0 { format!("{}", upg_count) } else { "—".into() };

        println!("{:<14} {:<11} {:<9} {:<8} {:>5} {:>4} {:>10}  {}",
            def.name, kind_str, def.manager, trust_str,
            pkg_count, upg_str, size, container_info);
    }

    Ok(())
}

// ── trust ─────────────────────────────────────────────────────────────────────

fn trust(name: &str, level: &str) -> Result<(), Box<dyn std::error::Error>> {
    let new_trust: TrustLevel = match level {
        "high"   => TrustLevel::High,
        "medium" => TrustLevel::Medium,
        "low"    => TrustLevel::Low,
        other    => return Err(format!("unknown trust level '{other}' (use: high, medium, low)").into()),
    };

    let dir  = user_soils_dir();
    let path = dir.join(format!("{name}.toml"));

    if !path.exists() {
        // Materialise a def for native PMs so we can modify it.
        let def = resolve_def(name)?;
        ensure_def_active(&def)?;
    }

    let content = std::fs::read_to_string(&path)?;
    let mut def: SoilDef = toml::from_str(&content)?;
    def.trust = new_trust;
    std::fs::write(&path, toml::to_string_pretty(&def)?)?;
    println!("trust for '{name}' set to '{level}'");
    Ok(())
}

// ── rm ────────────────────────────────────────────────────────────────────────

fn rm(name: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = load_config()?;
    let defs   = load_soil_defs()?;

    let def = defs.iter().find(|d| &d.name == name).cloned()
        .or_else(|| NativePm::from_name(name).map(|pm| pm.to_soil_def()));

    if let Some(def) = def {
        if def.kind == SoilKind::Container {
            let runtime   = def.container_runtime.clone().unwrap_or_default();
            let container = def.resolved_container_name();
            println!("destroying container '{container}' ...");
            match runtime {
                ContainerRuntime::Distrobox => {
                    Command::new("distrobox").args(["rm", "--force", &container]).status()?;
                }
                ContainerRuntime::Podman => {
                    Command::new("podman").args(["rm", "-f", &container]).status()?;
                }
                ContainerRuntime::Docker => {
                    Command::new("docker").args(["rm", "-f", &container]).status()?;
                }
            }
        }
    }

    // Remove soil def file from user dir if present.
    let def_path = user_soils_dir().join(format!("{name}.toml"));
    if def_path.exists() {
        std::fs::remove_file(&def_path)?;
    }

    // Remove from config.
    config.soils.retain(|s| s != name);
    save_user_config(&config)?;

    println!("soil '{name}' removed");
    Ok(())
}
