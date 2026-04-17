use std::io::{self, Write};
use std::process::Command;
use clap::Args as ClapArgs;
use crate::config::{load_config, resolve_soils, SoilDef, SoilKind, ContainerRuntime};
use crate::adapter::Adapter;
use crate::audit;

#[derive(ClapArgs)]
pub struct Args {
    /// Package to install
    pub package: String,
    /// Force a specific soil, skip waterfall
    #[arg(long)]
    pub soil: Option<String>,
    /// Install as a persistent fenced app
    #[arg(long)]
    pub fence: bool,
    /// Skip pre-install snapshot
    #[arg(long)]
    pub no_snapshot: bool,
    /// Show what would happen without doing it
    #[arg(long)]
    pub dry_run: bool,
    /// No prompts — pick the highest-priority soil automatically
    #[arg(long)]
    pub non_interactive: bool,
    /// Skip signature verification (logged as warning)
    #[arg(long)]
    pub skip_verify: bool,
    /// Auto-accept PM prompts (passes --noconfirm/-y to the underlying PM)
    #[arg(long)]
    pub yes: bool,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    let config = load_config()?;
    let mut soils = resolve_soils(&config)?;

    if soils.is_empty() {
        return Err("no soils configured — run `petal soil enable <name>`".into());
    }

    // --soil pins us to one specific soil, skipping the waterfall.
    if let Some(ref name) = args.soil {
        soils.retain(|s| &s.name == name);
        if soils.is_empty() {
            return Err(format!("soil '{name}' not found or not enabled").into());
        }
    }

    // ── Waterfall search ──────────────────────────────────────────────────────
    // Walk soils in priority order and collect every soil that has an exact
    // name match for the requested package.

    println!("searching for '{}' ...", args.package);
    let mut candidates: Vec<&SoilDef> = Vec::new();

    for soil in &soils {
        let adapter = Adapter::new(soil);
        match adapter.search(&args.package) {
            Ok(results) => {
                let found = results.iter().any(|r| {
                    r.name.eq_ignore_ascii_case(&args.package)
                });
                if found {
                    println!("  found in [{}]", soil.name);
                    candidates.push(soil);
                }
            }
            Err(e) => eprintln!("  [{}] search error: {e}", soil.name),
        }
    }

    if candidates.is_empty() {
        return Err(format!(
            "package '{}' not found in any enabled soil\n\
             tip: run `petal seed {}` to search for similar packages",
            args.package, args.package
        ).into());
    }

    // ── Soil selection ────────────────────────────────────────────────────────
    // Native soils install automatically (highest-priority wins).
    // Container soils always require explicit confirmation, even when there
    // is only one candidate, because the user may not realise a container
    // is involved. --non-interactive suppresses all prompts.

    let native: Vec<&SoilDef> = candidates.iter()
        .copied()
        .filter(|s| s.kind == SoilKind::Native || s.kind == SoilKind::Flatpak || s.kind == SoilKind::Nix)
        .collect();

    let chosen: &SoilDef = if !native.is_empty() {
        native[0]
    } else if args.non_interactive || args.soil.is_some() {
        // --non-interactive or --soil: user already chose, no prompt.
        candidates[0]
    } else {
        prompt_container_choice(&args.package, &candidates)?
    };

    // ── Dry run ───────────────────────────────────────────────────────────────

    if args.dry_run {
        println!("dry-run: would install '{}' from [{}]", args.package, chosen.name);
        if chosen.kind == SoilKind::Container {
            println!("         container: {}", chosen.resolved_container_name());
            println!("         runtime:   {:?}", chosen.container_runtime.clone().unwrap_or_default());
        }
        return Ok(());
    }

    // ── Snapshot ──────────────────────────────────────────────────────────────

    if !args.no_snapshot {
        match crate::snapshot::auto_snapshot(&format!("install {}", args.package)) {
            Ok(Some(m)) => println!("snapshot '{}' created", m.name),
            Ok(None)    => {}
            Err(e)      => eprintln!("warning: auto-snapshot failed: {e}"),
        }
    }

    // ── Install ───────────────────────────────────────────────────────────────

    println!("installing '{}' from [{}] ...", args.package, chosen.name);

    let adapter = Adapter::with_yes(chosen, args.yes);
    match adapter.install(&args.package) {
        Ok(()) => {
            println!("installed '{}'", args.package);
            audit::append("install", &args.package, &chosen.name, if args.skip_verify { "sig:skip" } else { "sig:ok" });
        }
        Err(e) => {
            audit::append("install-failed", &args.package, &chosen.name, &e.to_string());
            return Err(e);
        }
    }

    // ── Grafting (container soils) ────────────────────────────────────────────
    // Distrobox: `distrobox-export --app <package>` exports .desktop files to
    //   the host and wraps binaries so they launch inside the container.
    // Podman/Docker: graft manually by symlinking wrapper scripts (future).

    if chosen.kind == SoilKind::Container && !args.fence {
        graft(&args.package, chosen)?;
    }

    // Auto-resync the affected soil so petal.db stays current.
    super::sync::sync_soil(chosen)?;

    Ok(())
}

// ── Grafting ──────────────────────────────────────────────────────────────────

/// Export a container-installed package to the host using `distrobox-export`.
/// For Podman/Docker containers without distrobox, falls back to a manual
/// wrapper-script approach.
fn graft(package: &str, soil: &SoilDef) -> Result<(), Box<dyn std::error::Error>> {
    let runtime   = soil.container_runtime.clone().unwrap_or_default();
    let container = soil.resolved_container_name();

    match runtime {
        ContainerRuntime::Distrobox => {
            println!("grafting '{}' to host via distrobox-export ...", package);

            let local_bin = dirs_local_bin();
            let local_bin_str = local_bin.display().to_string();
            let desktop_dir = dirs_applications();

            // Export the .desktop file (makes app visible in launchers).
            let app_status = Command::new("distrobox")
                .args(["enter", "--name", &container, "--"])
                .args(["distrobox-export", "--app", package])
                .status()?;

            // Export the binary to ~/.local/bin.
            let bin_source = format!("/usr/bin/{}", package);
            let bin_status = Command::new("distrobox")
                .args(["enter", "--name", &container, "--"])
                .args(["distrobox-export", "--bin", &bin_source, "--export-path", &local_bin_str])
                .status()?;

            if app_status.success() || bin_status.success() {
                println!("grafted '{}' — available on host", package);
                audit::append("graft", package, &soil.name, "distrobox-export");

                // Record grafts to DB.
                // distrobox-export --app creates: ~/.local/share/applications/<container>-<pkg>.desktop
                let desktop_path = desktop_dir.join(format!("{}-{}.desktop", container, package));
                record_graft(package, &soil.name,
                    &desktop_path.display().to_string(),
                    &format!("/usr/share/applications/{}.desktop", package),
                    "desktop");

                // distrobox-export --bin creates: ~/.local/bin/<pkg>
                let bin_path = local_bin.join(package);
                record_graft(package, &soil.name,
                    &bin_path.display().to_string(),
                    &bin_source,
                    "binary");
            } else {
                eprintln!("warning: grafting '{}' may have failed — check `distrobox-export` output", package);
            }
        }
        ContainerRuntime::Podman | ContainerRuntime::Docker => {
            // Without distrobox, we create a small wrapper script in ~/.local/bin
            // that does `podman exec <container> /usr/bin/<package> "$@"`.
            let bin_dir = dirs_local_bin();
            std::fs::create_dir_all(&bin_dir)?;
            let wrapper = bin_dir.join(package);

            let engine = match runtime {
                ContainerRuntime::Podman => "podman",
                ContainerRuntime::Docker => "docker",
                _ => unreachable!(),
            };

            let script = format!(
                "#!/usr/bin/env sh\nexec {} exec -i {} /usr/bin/{} \"$@\"\n",
                engine, container, package
            );
            std::fs::write(&wrapper, script)?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o755))?;
            }
            println!("grafted '{}' → {}", package, wrapper.display());
            audit::append("graft", package, &soil.name, &format!("wrapper:{}", wrapper.display()));
            record_graft(package, &soil.name,
                &wrapper.display().to_string(),
                &format!("/usr/bin/{}", package),
                "binary");
        }
    }

    Ok(())
}

fn record_graft(plant: &str, soil: &str, host_path: &str, source_path: &str, kind: &str) {
    if let Ok(conn) = crate::db::open() {
        let g = crate::db::Graft {
            plant:       plant.to_string(),
            soil:        soil.to_string(),
            host_path:   host_path.to_string(),
            source_path: source_path.to_string(),
            kind:        kind.to_string(),
        };
        let _ = crate::db::upsert_graft(&conn, &g);
    }
}

fn dirs_local_bin() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    std::path::PathBuf::from(home).join(".local/bin")
}

fn dirs_applications() -> std::path::PathBuf {
    let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
    std::path::PathBuf::from(home).join(".local/share/applications")
}

// ── Prompts ───────────────────────────────────────────────────────────────────

/// Ask the user to confirm installing into a container soil, and pick one if
/// there are multiple container candidates.
fn prompt_container_choice<'a>(
    package: &str,
    candidates: &[&'a SoilDef],
) -> Result<&'a SoilDef, Box<dyn std::error::Error>> {
    println!();
    if candidates.len() == 1 {
        let s = candidates[0];
        let runtime = format!("{:?}", s.container_runtime.clone().unwrap_or_default()).to_lowercase();
        println!("'{}' was only found in the container soil [{}]", package, s.name);
        println!("  image:   {}", s.image.as_deref().unwrap_or("—"));
        println!("  runtime: {} / {}", runtime, s.resolved_container_name());
        print!("\nInstall into this container? [y/N]: ");
        io::stdout().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        if input.trim().eq_ignore_ascii_case("y") {
            return Ok(candidates[0]);
        }
        return Err("cancelled".into());
    }

    // Multiple container candidates — show a numbered list.
    println!("'{}' is only available in container soils:", package);
    for (i, s) in candidates.iter().enumerate() {
        let runtime = format!("{:?}", s.container_runtime.clone().unwrap_or_default()).to_lowercase();
        println!("  {}. [{}]  image: {}  runtime: {}/{}",
            i + 1, s.name,
            s.image.as_deref().unwrap_or("—"),
            runtime, s.resolved_container_name(),
        );
    }

    loop {
        print!("\nSelect container soil (or 'n' to cancel) [1]: ");
        io::stdout().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        let trimmed = input.trim();

        if trimmed.eq_ignore_ascii_case("n") {
            return Err("cancelled".into());
        }
        let idx: usize = if trimmed.is_empty() {
            1
        } else {
            match trimmed.parse::<usize>() {
                Ok(n) => n,
                Err(_) => {
                    if let Some(pos) = candidates.iter().position(|s| s.name == trimmed) {
                        return Ok(candidates[pos]);
                    }
                    println!("enter a number 1–{} or 'n' to cancel", candidates.len());
                    continue;
                }
            }
        };
        if idx >= 1 && idx <= candidates.len() {
            return Ok(candidates[idx - 1]);
        }
        println!("enter a number 1–{} or 'n' to cancel", candidates.len());
    }
}
