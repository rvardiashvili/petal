use std::io::{self, Write};
use std::process::Command;
use clap::{Args as ClapArgs, Subcommand};
use crate::fence::{self, container_name};
use crate::config::{FenceManifest, FencePermissions, FenceMount, SoilKind, ContainerRuntime};
use crate::adapter::Adapter;
use crate::audit;

#[derive(ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    pub command: FenceCommands,
}

#[derive(Subcommand)]
pub enum FenceCommands {
    /// Install a package into a persistent fenced environment
    Install(FenceInstallArgs),
    /// Launch a fenced app or run a one-off command in isolation
    Run(FenceRunArgs),
    /// Upgrade packages inside a fenced container
    Upgrade { app: String },
    /// Show info about a fenced app's packages
    Info { app: String },
    /// Pass raw commands to a fenced container's package manager
    Stem(FenceStemArgs),
    /// Edit the permission manifest of a fenced app
    Edit { app: String },
    /// List all fenced apps and their permissions
    List,
    /// Destroy a fenced app's container and remove its grafts
    Rm { app: String },
}

#[derive(ClapArgs)]
pub struct FenceInstallArgs {
    pub package: String,
    /// Soil to base the fenced container on (e.g. "ubuntu", "fedora")
    #[arg(long)]
    pub soil: Option<String>,
    /// Comma-separated permission list, skip wizard
    #[arg(long)]
    pub permissions: Option<String>,
    /// Install without grafting to host
    #[arg(long)]
    pub no_graft: bool,
}

#[derive(ClapArgs)]
pub struct FenceRunArgs {
    pub app: String,
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
    /// Override permissions for this run only
    #[arg(long)]
    pub permissions: Option<String>,
    /// Drop into a shell inside the container
    #[arg(long)]
    pub shell: bool,
}

#[derive(ClapArgs)]
pub struct FenceStemArgs {
    /// Fenced app whose container to exec into
    pub app: String,
    /// Raw arguments for the container's package manager
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub args: Vec<String>,
}

pub fn run(args: Args) -> Result<(), Box<dyn std::error::Error>> {
    match args.command {
        FenceCommands::Install(a)       => install(a),
        FenceCommands::Run(a)           => run_app(a),
        FenceCommands::Upgrade { app }  => upgrade(&app),
        FenceCommands::Info { app }     => info(&app),
        FenceCommands::Stem(a)          => stem(a),
        FenceCommands::Edit { app }     => edit(&app),
        FenceCommands::List             => list(),
        FenceCommands::Rm { app }       => rm(&app),
    }
}

// ── Helpers to resolve soil ───────────────────────────────────────────────────

/// Get all enabled container soils (only containers can be fenced).
fn container_soils() -> Result<Vec<crate::config::SoilDef>, Box<dyn std::error::Error>> {
    let config = crate::config::load_config()?;
    let soils  = crate::config::resolve_soils(&config)?;
    Ok(soils.into_iter().filter(|s| s.kind == SoilKind::Container).collect())
}

/// Prompt the user to pick a container soil for the fence.
fn prompt_soil_choice() -> Result<crate::config::SoilDef, Box<dyn std::error::Error>> {
    let soils = container_soils()?;
    if soils.is_empty() {
        return Err("no container soils enabled — run `petal soil enable <name>` first\n\
                     (e.g. `petal soil enable ubuntu`)".into());
    }
    if soils.len() == 1 {
        println!("using soil [{}]", soils[0].name);
        return Ok(soils[0].clone());
    }
    println!("\nAvailable container soils:");
    for (i, s) in soils.iter().enumerate() {
        let rt = format!("{:?}", s.container_runtime.clone().unwrap_or_default()).to_lowercase();
        println!("  {}. {} ({}, {})", i + 1, s.name,
            s.image.as_deref().unwrap_or("—"), rt);
    }
    loop {
        print!("\nSelect soil [1]: ");
        io::stdout().flush()?;
        let mut input = String::new();
        io::stdin().read_line(&mut input)?;
        let t = input.trim();
        let idx: usize = if t.is_empty() { 1 }
            else if let Ok(n) = t.parse::<usize>() { n }
            else if let Some(pos) = soils.iter().position(|s| s.name == t) { pos + 1 }
            else { println!("invalid"); continue; };
        if idx >= 1 && idx <= soils.len() { return Ok(soils[idx - 1].clone()); }
        println!("enter 1–{}", soils.len());
    }
}

/// Build the fence SoilDef from an app's manifest by resolving the source soil.
fn fence_soil(app: &str) -> Result<(FenceManifest, crate::config::SoilDef), Box<dyn std::error::Error>> {
    let manifest = fence::load_manifest(app)?;
    let source = fence::resolve_source_soil(&manifest)?;
    let soil = fence::soil_for_fence(app, &source);
    Ok((manifest, soil))
}

// ── install ───────────────────────────────────────────────────────────────────

fn install(args: FenceInstallArgs) -> Result<(), Box<dyn std::error::Error>> {
    let app = &args.package;

    // 1. Resolve which soil to base the fence on.
    let source_soil = if let Some(ref name) = args.soil {
        let config = crate::config::load_config()?;
        let soils  = crate::config::resolve_soils(&config)?;
        soils.into_iter().find(|s| s.name == *name)
            .ok_or_else(|| format!("soil '{name}' not found or not enabled"))?
    } else {
        prompt_soil_choice()?
    };

    // 2. Determine permissions.
    let perms = if let Some(ref perm_str) = args.permissions {
        fence::parse_permissions(perm_str)
    } else {
        wizard(app)?
    };
    warn_dangerous(&perms);

    // 3. Create the fence container.
    //    Fences ALWAYS use podman/docker directly, never distrobox.
    //    Distrobox adds its own init/entrypoint/home-sharing which defeats
    //    the point of fencing. We take the image from the soil and create
    //    a plain container — fast, clean, no commit step needed later.
    let cname  = container_name(app);
    let image  = source_soil.image.as_deref().unwrap_or("docker.io/library/ubuntu:24.04");
    let engine = if fence::bin_exists("podman") { "podman" } else { "docker" };

    // Get host timezone so the container doesn't prompt for it.
    let tz = std::fs::read_link("/etc/localtime")
        .ok()
        .and_then(|p| p.to_str().and_then(|s| s.strip_prefix("/usr/share/zoneinfo/")).map(String::from))
        .or_else(|| std::fs::read_to_string("/etc/timezone").ok().map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "UTC".into());

    println!("creating fenced container '{cname}' from {image} via {engine} ...");
    let s = Command::new(engine)
        .args([
            "create", "--name", &cname,
            "-e", "DEBIAN_FRONTEND=noninteractive",
            "-e", &format!("TZ={tz}"),
            image, "sleep", "infinity",
        ])
        .status()?;
    if !s.success() { return Err(format!("{engine} create failed for '{cname}'").into()); }
    Command::new(engine).args(["start", &cname]).status()?;

    // 4. Install the package using the adapter.
    //    Build a soil def that points at this container via podman/docker
    //    (not distrobox) so the adapter execs directly into it.
    let mut fence_soil_def = fence::soil_for_fence(app, &source_soil);
    fence_soil_def.container_runtime = Some(if engine == "podman" {
        ContainerRuntime::Podman
    } else {
        ContainerRuntime::Docker
    });

    let adapter = Adapter::new(&fence_soil_def);

    // Fresh container has no package index — refresh first.
    println!("refreshing package database ...");
    if let Err(e) = adapter.refresh() {
        eprintln!("warning: refresh failed: {e}");
    }

    println!("installing '{app}' via [{}] adapter ...", source_soil.manager);
    if let Err(e) = adapter.install(app) {
        let _ = Command::new(engine).args(["rm", "-f", &cname]).status();
        return Err(format!("failed to install '{app}': {e}").into());
    }

    // Commit the container to an image NOW (during install, not first run).
    // This way `fence run` is instant — no commit step on first launch.
    let img = format!("petal-fence-img-{app}");
    println!("saving container image ...");
    Command::new(engine).args(["commit", &cname, &img]).status()?;

    // Stop and remove the build container — we run from the image now.
    Command::new(engine).args(["stop", &cname]).status()?;
    Command::new(engine).args(["rm", "-f", &cname]).status()?;

    // 5. Save manifest.
    let manifest = FenceManifest {
        name:  app.to_string(),
        soil:  source_soil.name.clone(),
        graft: !args.no_graft,
        permissions: perms.clone(),
    };
    fence::save_manifest(&manifest)?;
    println!("saved manifest: {}", fence::manifest_path(app).display());

    // 6. Graft.
    if !args.no_graft {
        graft_fence_app(app)?;
    }

    audit::append("fence install", app, &source_soil.name,
        &fence::format_permissions_short(&perms));
    println!("fenced '{app}' installed (soil: {}) — run with `petal fence run {app}`", source_soil.name);
    Ok(())
}

// ── run ───────────────────────────────────────────────────────────────────────

fn run_app(args: FenceRunArgs) -> Result<(), Box<dyn std::error::Error>> {
    let app = &args.app;
    let (mut manifest, _) = fence_soil(app)?;

    if let Some(ref perm_str) = args.permissions {
        manifest.permissions = fence::parse_permissions(perm_str);
    }

    let engine = if fence::bin_exists("podman") { "podman" } else { "docker" };
    let img = format!("petal-fence-img-{app}");
    let run_name = format!("{}-run", container_name(app));

    audit::append("fence run", app, &manifest.soil,
        &fence::format_permissions_short(&manifest.permissions));

    // Check if the persistent run container already exists.
    let inspect = Command::new(engine)
        .args(["inspect", "--format", "{{.State.Status}}", &run_name])
        .output()?;
    let container_exists = inspect.status.success();
    let state = String::from_utf8_lossy(&inspect.stdout).trim().to_string();

    if !container_exists {
        // First run — create a persistent container with permission flags.
        // This is the only slow part; subsequent runs just start + exec.
        let exists = Command::new(engine).args(["image", "exists", &img]).status()?;
        if !exists.success() {
            return Err(format!(
                "fence image for '{app}' not found — reinstall with `petal fence rm {app} && petal fence install {app}`"
            ).into());
        }

        let flags = fence::container_run_flags(app, &manifest);
        let mut create_args: Vec<String> = vec!["create".into()];
        create_args.extend(flags.into_iter().map(|f| {
            if f == container_name(app) { run_name.clone() } else { f }
        }));
        create_args.push(img.clone());
        create_args.extend(["sleep".into(), "infinity".into()]);
        let s = Command::new(engine).args(&create_args)
            .stdout(std::process::Stdio::null()).status()?;
        if !s.success() {
            return Err("failed to create fence run container".into());
        }
    }

    // Start the container if not running. Suppress ID output.
    if !container_exists || state != "running" {
        Command::new(engine).args(["start", &run_name])
            .stdout(std::process::Stdio::null()).status()?;
    }

    // Exec into the running container — this is fast.
    let mut exec_args = vec!["exec".into(), "-it".into(), run_name.clone()];
    if args.shell {
        exec_args.push("/bin/sh".into());
    } else {
        exec_args.push(format!("/usr/bin/{app}"));
        exec_args.extend(args.args.clone());
    }

    let status = Command::new(engine).args(&exec_args).status()?;
    std::process::exit(status.code().unwrap_or(1));
}

// ── upgrade ───────────────────────────────────────────────────────────────────

fn upgrade(app: &str) -> Result<(), Box<dyn std::error::Error>> {
    let (manifest, soil) = fence_soil(app)?;
    println!("upgrading packages in fenced container [{}] ...", app);
    let adapter = Adapter::new(&soil);
    adapter.update()?;
    audit::append("fence upgrade", app, &manifest.soil, "ok");
    println!("fenced '{app}' upgraded");
    Ok(())
}

// ── info ──────────────────────────────────────────────────────────────────────

fn info(app: &str) -> Result<(), Box<dyn std::error::Error>> {
    let manifest = fence::load_manifest(app)?;
    let source = fence::resolve_source_soil(&manifest)?;
    let cname = container_name(app);
    let runtime = source.container_runtime.clone().unwrap_or_default();

    println!("{app}");
    println!("{}", "─".repeat(40));
    println!("  soil:        {}", manifest.soil);
    println!("  container:   {cname}");
    println!("  image:       {}", source.image.as_deref().unwrap_or("—"));
    println!("  runtime:     {:?}", runtime);
    println!("  adapter:     {}", source.manager);
    println!("  permissions: {}", fence::format_permissions_short(&manifest.permissions));
    println!("  graft:       {}", manifest.graft);
    println!("  status:      {}", container_status(&cname, &runtime));
    println!();

    // Show PM-level info via the adapter.
    let soil = fence::soil_for_fence(app, &source);
    Adapter::new(&soil).info(app).ok();
    Ok(())
}

// ── stem ──────────────────────────────────────────────────────────────────────

fn stem(args: FenceStemArgs) -> Result<(), Box<dyn std::error::Error>> {
    let (manifest, _soil) = fence_soil(&args.app)?;
    let source = fence::resolve_source_soil(&manifest)?;
    let cname   = container_name(&args.app);
    let runtime = source.container_runtime.clone().unwrap_or_default();

    audit::append("fence stem", &args.args.join(" "), &manifest.soil, "");

    let status = match runtime {
        ContainerRuntime::Distrobox => Command::new("distrobox")
            .args(["enter", "--name", &cname, "--"])
            .args(&args.args).status()?,
        _ => {
            let engine = fence::engine_binary(&runtime);
            Command::new(engine).args(["exec", "-it", &cname]).args(&args.args).status()?
        }
    };
    std::process::exit(status.code().unwrap_or(1));
}

// ── edit ──────────────────────────────────────────────────────────────────────

fn edit(app: &str) -> Result<(), Box<dyn std::error::Error>> {
    let path = fence::manifest_path(app);
    if !path.exists() { return Err(format!("no manifest for '{app}'").into()); }
    let editor = std::env::var("EDITOR").unwrap_or_else(|_| "vi".into());
    Command::new(&editor).arg(&path).status()?;
    match fence::load_manifest(app) {
        Ok(m) => println!("permissions: {}", fence::format_permissions_short(&m.permissions)),
        Err(e) => eprintln!("warning: manifest has errors: {e}"),
    }
    Ok(())
}

// ── list ──────────────────────────────────────────────────────────────────────

fn list() -> Result<(), Box<dyn std::error::Error>> {
    let manifests = fence::list_manifests();
    if manifests.is_empty() {
        println!("no fenced apps — run `petal fence install <package>`");
        return Ok(());
    }

    println!("{:<20} {:<10} {:<12} {}",
        "NAME", "STATUS", "SOIL", "PERMISSIONS");
    println!("{}", "─".repeat(80));

    for m in &manifests {
        let run_name = format!("{}-run", container_name(&m.name));
        // Fences always use podman/docker.
        let rt = if fence::bin_exists("podman") { ContainerRuntime::Podman } else { ContainerRuntime::Docker };
        let status = container_status(&run_name, &rt);
        let perms = fence::format_permissions_short(&m.permissions);
        println!("{:<20} {:<10} {:<12} {}", m.name, status, m.soil, perms);
    }
    Ok(())
}

// ── rm ────────────────────────────────────────────────────────────────────────

fn rm(app: &str) -> Result<(), Box<dyn std::error::Error>> {
    let cname = container_name(app);
    let manifest = fence::load_manifest(app).ok();
    // Fences are always podman/docker containers (never distrobox).
    let engine = if fence::bin_exists("podman") { "podman" } else { "docker" };
    let run_name = format!("{cname}-run");
    // Force-remove all related containers (build + run). --time 0 skips
    // the 10s SIGTERM grace period. Ignore errors for non-existent containers.
    for name in [&run_name, &cname] {
        let _ = Command::new(engine).args(["rm", "-f", "--time", "0", name])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    }
    let img = format!("petal-fence-img-{app}");
    let _ = Command::new(engine).args(["rmi", "-f", &img])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();

    // Remove grafts.
    let home = std::env::var("HOME").unwrap_or("/tmp".into());
    let _ = std::fs::remove_file(format!("{home}/.local/bin/{app}"));
    let _ = std::fs::remove_file(format!("{home}/.local/share/applications/petal-fence-{app}.desktop"));

    // Remove graft records from DB.
    if let Ok(conn) = crate::db::open() {
        let _ = conn.execute("DELETE FROM grafts WHERE plant = ?1 AND soil LIKE 'fence%'",
            rusqlite::params![app]);
    }

    fence::delete_manifest(app);
    audit::append("fence rm", app, manifest.as_ref().map(|m| m.soil.as_str()).unwrap_or("?"), "");
    println!("fenced '{app}' removed");
    Ok(())
}

// ── Grafting ──────────────────────────────────────────────────────────────────

fn graft_fence_app(app: &str) -> Result<(), Box<dyn std::error::Error>> {
    let home = std::env::var("HOME").unwrap_or("/tmp".into());
    let bin_dir = format!("{home}/.local/bin");
    std::fs::create_dir_all(&bin_dir)?;
    let wrapper_path = format!("{bin_dir}/{app}");
    std::fs::write(&wrapper_path, format!("#!/usr/bin/env sh\nexec petal fence run {app} \"$@\"\n"))?;
    #[cfg(unix)]
    { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(&wrapper_path, std::fs::Permissions::from_mode(0o755))?; }
    if let Ok(conn) = crate::db::open() {
        let _ = crate::db::upsert_graft(&conn, &crate::db::Graft {
            plant: app.into(), soil: format!("fence-{app}"),
            host_path: wrapper_path.clone(), source_path: format!("/usr/bin/{app}"),
            kind: "binary".into(),
        });
    }
    println!("grafted '{app}' → {wrapper_path}");
    Ok(())
}

// ── Interactive permission wizard ─────────────────────────────────────────────

fn wizard(app: &str) -> Result<FencePermissions, Box<dyn std::error::Error>> {
    println!("\nSetting up fenced environment for '{app}'");
    println!();
    let mut p = FencePermissions::default();

    println!("─── Network ───");
    if ask_yn("  Allow network access?", false)? {
        p.network = ask_choice("  Full internet or local only?", &["full", "local"], "full")?;
    }
    println!("─── Display ───");
    if ask_yn("  Allow display access?", false)? {
        p.display = ask_choice("  Display server?", &["wayland", "x11", "both"], "wayland")?;
    }
    println!("─── Audio ───");
    p.audio = ask_yn("  Allow audio?", false)?;
    println!("─── Camera ───");
    p.camera = ask_yn("  Allow camera access?", false)?;
    println!("─── GPU ───");
    p.gpu = ask_yn("  Allow GPU acceleration?", false)?;
    println!("─── Filesystem ───");
    if ask_yn("  Mount any host directories?", false)? {
        loop {
            print!("  Path (e.g. ~/Downloads): "); io::stdout().flush()?;
            let mut path = String::new(); io::stdin().read_line(&mut path)?;
            let path = path.trim().to_string();
            if path.is_empty() { break; }
            let mode = ask_choice("  Access mode?", &["ro", "rw"], "ro")?;
            p.mounts.push(FenceMount { path, mode });
            if !ask_yn("  Add another?", false)? { break; }
        }
    }
    println!("─── Advanced ───");
    if ask_yn("  Allow D-Bus session bus?", false)? { p.dbus = "session".into(); }
    p.ipc = ask_yn("  Share IPC namespace?", false)?;
    p.usb = ask_yn("  Allow USB access?", false)?;
    p.tmp = ask_yn("  Share /tmp?", false)?;

    println!("\nSummary: {}", fence::format_permissions_short(&p));
    if !ask_yn("Save and install?", true)? { return Err("cancelled".into()); }
    Ok(p)
}

fn ask_yn(prompt: &str, default: bool) -> Result<bool, Box<dyn std::error::Error>> {
    let hint = if default { "[Y/n]" } else { "[y/N]" };
    print!("{prompt} {hint}: "); io::stdout().flush()?;
    let mut input = String::new(); io::stdin().read_line(&mut input)?;
    let t = input.trim().to_lowercase();
    Ok(if t.is_empty() { default } else { t.starts_with('y') })
}

fn ask_choice(prompt: &str, opts: &[&str], default: &str) -> Result<String, Box<dyn std::error::Error>> {
    print!("{prompt} [{}] (default: {default}): ", opts.join("/")); io::stdout().flush()?;
    let mut input = String::new(); io::stdin().read_line(&mut input)?;
    let t = input.trim();
    Ok(if t.is_empty() || !opts.contains(&t) { default.into() } else { t.into() })
}

fn container_status(name: &str, rt: &ContainerRuntime) -> String {
    let engine = fence::engine_binary(rt);
    Command::new(engine).args(["inspect", "--format", "{{.State.Status}}", name]).output()
        .ok().filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "not created".into())
}

fn warn_dangerous(p: &FencePermissions) {
    if matches!(p.dbus.as_str(), "system" | "both") {
        eprintln!("WARNING: system D-Bus gives broad control over system services.");
    }
    if p.ipc { eprintln!("WARNING: shared IPC allows communication with all host processes."); }
    for c in &p.capabilities { eprintln!("WARNING: capability '{c}' escalates container privileges."); }
}
