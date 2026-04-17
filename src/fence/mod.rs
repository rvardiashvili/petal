// Fence: persistent and one-off isolated app management.
//
// A fenced app reuses the existing soil infrastructure. You specify which
// enabled soil to install from (e.g. "ubuntu", "fedora") and petal creates
// a dedicated container for that app using the same runtime, image, and
// adapter as the soil. No separate container system — fence IS a soil
// container scoped to one app with a permission manifest on top.

use std::path::PathBuf;
use crate::config::{
    FenceManifest, FencePermissions, FenceMount, ContainerRuntime,
    SoilDef, SoilKind, TrustLevel, StorageDriver,
    fence_manifests_dir,
};

// ── Container naming ──────────────────────────────────────────────────────────

pub fn container_name(app: &str) -> String {
    format!("petal-fence-{app}")
}

// ── Fence → Soil bridging ─────────────────────────────────────────────────────

/// Build a SoilDef for a fenced app by cloning the source soil and
/// overriding the container name to be fence-specific.
///
/// This means the fenced app uses the exact same image, manager, adapter,
/// and runtime as the soil it came from. No guessing, no hardcoding.
pub fn soil_for_fence(app: &str, source_soil: &SoilDef) -> SoilDef {
    SoilDef {
        name:              format!("fence-{app}"),
        kind:              SoilKind::Container,
        image:             source_soil.image.clone(),
        manager:           source_soil.manager.clone(),
        trust:             TrustLevel::Low,
        storage_driver:    StorageDriver::default(),
        container_runtime: source_soil.container_runtime.clone(),
        container_name:    Some(container_name(app)),
    }
}

/// Resolve the source soil for a manifest by name from the enabled soils.
pub fn resolve_source_soil(
    manifest: &FenceManifest,
) -> Result<SoilDef, Box<dyn std::error::Error>> {
    let config = crate::config::load_config()?;
    let soils  = crate::config::resolve_soils(&config)?;
    soils.into_iter()
        .find(|s| s.name == manifest.soil)
        .ok_or_else(|| format!(
            "fence source soil '{}' is not enabled — run `petal soil enable {}`",
            manifest.soil, manifest.soil
        ).into())
}

// ── Manifest I/O ──────────────────────────────────────────────────────────────

pub fn manifest_path(app: &str) -> PathBuf {
    fence_manifests_dir().join(format!("{app}.toml"))
}

pub fn load_manifest(app: &str) -> Result<FenceManifest, Box<dyn std::error::Error>> {
    let path = manifest_path(app);
    if !path.exists() {
        return Err(format!("no fence manifest for '{app}' — run `petal fence install {app}` first").into());
    }
    Ok(toml::from_str(&std::fs::read_to_string(&path)?)?)
}

pub fn save_manifest(manifest: &FenceManifest) -> Result<(), Box<dyn std::error::Error>> {
    let dir = fence_manifests_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(format!("{}.toml", manifest.name)), toml::to_string_pretty(manifest)?)?;
    Ok(())
}

pub fn delete_manifest(app: &str) { let _ = std::fs::remove_file(manifest_path(app)); }

pub fn list_manifests() -> Vec<FenceManifest> {
    let dir = fence_manifests_dir();
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            if entry.path().extension().and_then(|e| e.to_str()) == Some("toml") {
                if let Ok(c) = std::fs::read_to_string(entry.path()) {
                    if let Ok(m) = toml::from_str::<FenceManifest>(&c) { out.push(m); }
                }
            }
        }
    }
    out
}

// ── Runtime helpers ───────────────────────────────────────────────────────────

pub fn engine_binary(rt: &ContainerRuntime) -> &'static str {
    match rt {
        ContainerRuntime::Distrobox => if bin_exists("podman") { "podman" } else { "docker" },
        ContainerRuntime::Podman => "podman",
        ContainerRuntime::Docker => "docker",
    }
}

pub fn bin_exists(b: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(b).is_file()))
        .unwrap_or(false)
}

// ── Permission shorthand parsing ──────────────────────────────────────────────

pub fn parse_permissions(s: &str) -> FencePermissions {
    let mut p = FencePermissions::default();
    for token in s.split(',').map(str::trim) {
        match token {
            "net"          => p.network = "full".into(),
            "net-local"    => p.network = "local".into(),
            "wayland"      => p.display = "wayland".into(),
            "x11"          => p.display = "x11".into(),
            "audio"        => p.audio = true,
            "camera"       => p.camera = true,
            "gpu"          => p.gpu = true,
            "dbus-session" => p.dbus = "session".into(),
            "dbus-system"  => p.dbus = "system".into(),
            "ipc"          => p.ipc = true,
            "usb"          => p.usb = true,
            "tmp"          => p.tmp = true,
            t if t.starts_with("home-ro:") => p.mounts.push(FenceMount { path: t[8..].into(), mode: "ro".into() }),
            t if t.starts_with("home-rw:") => p.mounts.push(FenceMount { path: t[8..].into(), mode: "rw".into() }),
            "home-ro"                      => p.mounts.push(FenceMount { path: "~".into(), mode: "ro".into() }),
            t if t.starts_with("cap-add:") => p.capabilities.push(t[8..].into()),
            _ => eprintln!("warning: unknown permission '{token}'"),
        }
    }
    p
}

pub fn format_permissions_short(p: &FencePermissions) -> String {
    let mut parts = Vec::new();
    match p.network.as_str() { "full" => parts.push("net".into()), "local" => parts.push("net-local".into()), _ => {} }
    match p.display.as_str() { "wayland" => parts.push("wayland".into()), "x11" => parts.push("x11".into()), "both" => { parts.push("wayland".into()); parts.push("x11".into()); } _ => {} }
    if p.audio  { parts.push("audio".into()); }
    if p.camera { parts.push("camera".into()); }
    if p.gpu    { parts.push("gpu".into()); }
    match p.dbus.as_str() { "session" => parts.push("dbus-session".into()), "system" => parts.push("dbus-system".into()), "both" => { parts.push("dbus-session".into()); parts.push("dbus-system".into()); } _ => {} }
    if p.ipc { parts.push("ipc".into()); }
    if p.usb { parts.push("usb".into()); }
    if p.tmp { parts.push("tmp".into()); }
    for m in &p.mounts { parts.push(format!("home-{}:{}", m.mode, m.path)); }
    for c in &p.capabilities { parts.push(format!("cap-add:{c}")); }
    if parts.is_empty() { "none".into() } else { parts.join(", ") }
}

// ── Podman/Docker flag building ───────────────────────────────────────────────

pub fn container_run_flags(name: &str, manifest: &FenceManifest) -> Vec<String> {
    let p = &manifest.permissions;
    let home = std::env::var("HOME").unwrap_or("/home/user".into());
    let user = std::env::var("USER").unwrap_or("user".into());

    let xdg = std::env::var("XDG_RUNTIME_DIR").unwrap_or(format!("/run/user/{}", uid()));

    let mut f: Vec<String> = vec![
        "--name".into(), container_name(name),
        "--userns".into(), "keep-id".into(),
        "--security-opt".into(), "label=disable".into(),
        "--hostname".into(), container_name(name),
        "-e".into(), format!("HOME={home}"),
        "-e".into(), format!("USER={user}"),
        "-e".into(), format!("TERM={}", std::env::var("TERM").unwrap_or("xterm".into())),
        // Fontconfig needs a writable cache dir.
        "--tmpfs".into(), format!("{home}/.cache/fontconfig:rw"),
        // Suppress accessibility bus warnings by providing the socket if it exists.
    ];

    // at-spi accessibility bus.
    let atspi = format!("{xdg}/at-spi");
    if std::path::Path::new(&atspi).exists() {
        f.extend(["-v".into(), format!("{atspi}:{atspi}")]);
    }

    match p.network.as_str() {
        "none" => f.extend(["--network".into(), "none".into()]),
        "local" => f.extend(["--network".into(), "slirp4netns:allow_host_loopback=true".into()]),
        _ => {}
    }

    if matches!(p.display.as_str(), "wayland" | "both") {
        let wl = std::env::var("WAYLAND_DISPLAY").unwrap_or("wayland-0".into());
        f.extend(["-v".into(), format!("{xdg}/{wl}:/tmp/{wl}"), "-e".into(), format!("WAYLAND_DISPLAY=/tmp/{wl}"), "-e".into(), "XDG_RUNTIME_DIR=/tmp".into()]);
    }
    if matches!(p.display.as_str(), "x11" | "both") {
        let d = std::env::var("DISPLAY").unwrap_or(":0".into());
        f.extend(["-v".into(), "/tmp/.X11-unix:/tmp/.X11-unix".into(), "-e".into(), format!("DISPLAY={d}")]);
    }
    if p.audio {
        let pw = format!("{xdg}/pipewire-0"); let pulse = format!("{xdg}/pulse");
        if std::path::Path::new(&pw).exists() { f.extend(["-v".into(), format!("{pw}:/tmp/pipewire-0")]); }
        if std::path::Path::new(&pulse).exists() { f.extend(["-v".into(), format!("{pulse}:/tmp/pulse")]); }
    }
    if p.camera { if let Ok(e) = std::fs::read_dir("/dev") { for e in e.flatten() { let n = e.file_name().to_string_lossy().to_string(); if n.starts_with("video") { f.extend(["--device".into(), format!("/dev/{n}")]); } } } }
    if p.gpu { f.extend(["--device".into(), "/dev/dri".into()]); }
    if p.usb { f.extend(["--device".into(), "/dev/bus/usb".into()]); }
    if matches!(p.dbus.as_str(), "session" | "both") {
        if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
            if let Some(path) = addr.strip_prefix("unix:path=") { f.extend(["-v".into(), format!("{path}:{path}"), "-e".into(), format!("DBUS_SESSION_BUS_ADDRESS={addr}")]); }
        }
    }
    if matches!(p.dbus.as_str(), "system" | "both") { f.extend(["-v".into(), "/var/run/dbus/system_bus_socket:/var/run/dbus/system_bus_socket".into()]); }
    if p.ipc { f.extend(["--ipc".into(), "host".into()]); }
    if p.tmp { f.extend(["-v".into(), "/tmp:/tmp".into()]); }
    for m in &p.mounts { let exp = m.path.replace('~', &home); f.extend(["-v".into(), format!("{exp}:{exp}:{}", m.mode)]); }
    for c in &p.capabilities { f.extend(["--cap-add".into(), c.clone()]); }

    // ── Host integration for native look (same approach as distrobox) ────────
    // Mount themes, icons, fonts, cursor themes, and GTK/Qt config read-only.
    for dir in [
        "/usr/share/themes",
        "/usr/share/icons",
        "/usr/share/fonts",
        "/usr/share/fontconfig",
        "/etc/fonts",
        &format!("{home}/.local/share/themes"),
        &format!("{home}/.local/share/icons"),
        &format!("{home}/.local/share/fonts"),
        &format!("{home}/.config/gtk-3.0"),
        &format!("{home}/.config/gtk-4.0"),
        &format!("{home}/.config/dconf"),
        &format!("{home}/.config/fontconfig"),
        &format!("{home}/.icons"),
        &format!("{home}/.themes"),
        &format!("{home}/.fonts"),
    ] {
        if std::path::Path::new(dir).exists() {
            f.extend(["-v".into(), format!("{dir}:{dir}:ro")]);
        }
    }

    // Set environment variables that GTK/Qt apps read for theming.
    // This is what makes apps actually USE the mounted themes.
    if let Ok(theme) = std::env::var("GTK_THEME") {
        f.extend(["-e".into(), format!("GTK_THEME={theme}")]);
    }
    if let Ok(icon_theme) = std::env::var("XCURSOR_THEME") {
        f.extend(["-e".into(), format!("XCURSOR_THEME={icon_theme}")]);
    }
    if let Ok(cursor_size) = std::env::var("XCURSOR_SIZE") {
        f.extend(["-e".into(), format!("XCURSOR_SIZE={cursor_size}")]);
    }
    // Tell GTK/Qt to look for themes in both system and user paths.
    f.extend(["-e".into(), format!(
        "XDG_DATA_DIRS=/usr/local/share:/usr/share:{home}/.local/share"
    )]);
    // When display is enabled, GTK apps need dbus session + dconf to read theme settings.
    // Auto-mount these even if the user didn't explicitly request dbus-session —
    // without this, GTK falls back to Adwaita and ignores host themes.
    if matches!(p.display.as_str(), "wayland" | "x11" | "both") {
        // dconf runtime database.
        let dconf_rt = format!("{xdg}/dconf");
        if std::path::Path::new(&dconf_rt).exists() {
            f.extend(["-v".into(), format!("{dconf_rt}:{dconf_rt}")]);
        }
        // dbus session socket — needed for gsettings/dconf to work.
        if !matches!(p.dbus.as_str(), "session" | "both") {
            if let Ok(addr) = std::env::var("DBUS_SESSION_BUS_ADDRESS") {
                if let Some(path) = addr.strip_prefix("unix:path=") {
                    if std::path::Path::new(path).exists() {
                        f.extend([
                            "-v".into(), format!("{path}:{path}"),
                            "-e".into(), format!("DBUS_SESSION_BUS_ADDRESS={addr}"),
                        ]);
                    }
                }
            }
        }
    }

    f
}

fn uid() -> u32 {
    std::env::var("UID").or_else(|_| std::env::var("EUID")).ok().and_then(|s| s.parse().ok()).unwrap_or(1000)
}
