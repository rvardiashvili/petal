// Soil lifecycle: enable, disable, query installed packages, resource usage.
// Each soil delegates package operations to its adapter (see adapter module).

use crate::config::{SoilDef, SoilKind, TrustLevel, StorageDriver, ContainerRuntime};

// ── Native package managers ───────────────────────────────────────────────────

/// Known package managers that can run directly on the host or as container soils.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativePm {
    /// Petal itself — treats the petal binary as a self-updating package.
    /// Always present; upgrades pull from GitHub releases.
    Petal,
    Pacman,
    /// AUR helper for Arch. pacman-compatible CLI with AUR support on top.
    Yay,
    Apt,
    Dnf,
    Zypper,
    Apk,
    Xbps,
    Emerge,
    Nix,
    Snap,
    Flatpak,
}

impl NativePm {
    /// The name used in SoilDef.manager and in petal.toml soil lists.
    pub fn manager_name(self) -> &'static str {
        match self {
            Self::Petal   => "petal-self",
            Self::Pacman  => "pacman",
            Self::Yay     => "yay",
            Self::Apt     => "apt",
            Self::Dnf     => "dnf",
            Self::Zypper  => "zypper",
            Self::Apk     => "apk",
            Self::Xbps    => "xbps",
            Self::Emerge  => "emerge",
            Self::Nix     => "nix",
            Self::Snap    => "snap",
            Self::Flatpak => "flatpak",
        }
    }

    /// The soil name (as used in petal.toml). Usually the same as manager
    /// name, but "petal-self" is unwieldy — the soil is just "petal".
    pub fn soil_name(self) -> &'static str {
        match self {
            Self::Petal => "petal",
            _           => self.manager_name(),
        }
    }

    /// The binary to probe for in PATH when auto-detecting this manager.
    pub fn binary(self) -> &'static str {
        match self {
            Self::Petal   => "petal",
            Self::Pacman  => "pacman",
            Self::Yay     => "yay",
            Self::Apt     => "apt-get",
            Self::Dnf     => "dnf",
            Self::Zypper  => "zypper",
            Self::Apk     => "apk",
            Self::Xbps    => "xbps-install",
            Self::Emerge  => "emerge",
            Self::Nix     => "nix",
            Self::Snap    => "snap",
            Self::Flatpak => "flatpak",
        }
    }

    /// Synthesise a native SoilDef from built-in knowledge.
    pub fn to_soil_def(self) -> SoilDef {
        let kind = match self {
            Self::Flatpak => SoilKind::Flatpak,
            Self::Nix     => SoilKind::Nix,
            _             => SoilKind::Native,
        };
        let trust = match self {
            Self::Snap | Self::Flatpak => TrustLevel::Medium,
            _                          => TrustLevel::High,
        };
        SoilDef {
            name:              self.soil_name().to_string(),
            kind,
            image:             None,
            manager:           self.manager_name().to_string(),
            trust,
            storage_driver:    StorageDriver::Overlay,
            container_runtime: None,
            container_name:    None,
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "petal"   => Some(Self::Petal),
            "pacman"  => Some(Self::Pacman),
            "yay"     => Some(Self::Yay),
            "apt"     => Some(Self::Apt),
            "dnf"     => Some(Self::Dnf),
            "zypper"  => Some(Self::Zypper),
            "apk"     => Some(Self::Apk),
            "xbps"    => Some(Self::Xbps),
            "emerge"  => Some(Self::Emerge),
            "nix"     => Some(Self::Nix),
            "snap"    => Some(Self::Snap),
            "flatpak" => Some(Self::Flatpak),
            _         => None,
        }
    }
}

// ── Well-known container soil templates ───────────────────────────────────────

/// A pre-configured container soil template.
/// These are written to `~/.config/petal/soils.d/examples/` so users can
/// copy and customise them without petal registering them automatically.
pub struct ContainerSoilTemplate {
    /// Soil name (also the filename stem).
    pub name:        &'static str,
    /// OCI image to pull.
    pub image:       &'static str,
    /// Package manager adapter to use inside the container.
    pub manager:     &'static str,
    /// Human-readable description written as a TOML comment.
    pub description: &'static str,
    /// Default trust level for this container type.
    pub trust:       TrustLevel,
}

impl ContainerSoilTemplate {
    pub fn to_soil_def(&self) -> SoilDef {
        SoilDef {
            name:              self.name.to_string(),
            kind:              SoilKind::Container,
            image:             Some(self.image.to_string()),
            manager:           self.manager.to_string(),
            trust:             self.trust.clone(),
            storage_driver:    StorageDriver::Overlay,
            // Distrobox is the default — it provides automatic $HOME, display,
            // audio, and USB integration, and distrobox-export maps directly
            // to petal's graft concept.
            container_runtime: Some(ContainerRuntime::Distrobox),
            container_name:    Some(format!("petal-{}", self.name)),
        }
    }
}

/// All well-known container soil templates shipped with petal.
pub const CONTAINER_TEMPLATES: &[ContainerSoilTemplate] = &[
    ContainerSoilTemplate {
        name:        "ubuntu",
        image:       "docker.io/library/ubuntu:24.04",
        manager:     "apt",
        trust:       TrustLevel::Medium,
        description: "Ubuntu 24.04 LTS — large package selection, PPAs via apt-add-repository",
    },
    ContainerSoilTemplate {
        name:        "fedora",
        image:       "docker.io/library/fedora:latest",
        manager:     "dnf",
        trust:       TrustLevel::Medium,
        description: "Fedora latest — bleeding-edge RPMs, COPR repos",
    },
    ContainerSoilTemplate {
        name:        "alpine",
        image:       "docker.io/library/alpine:latest",
        manager:     "apk",
        trust:       TrustLevel::Medium,
        description: "Alpine Linux latest — minimal footprint, musl libc",
    },
    ContainerSoilTemplate {
        name:        "opensuse",
        image:       "docker.io/opensuse/tumbleweed:latest",
        manager:     "zypper",
        trust:       TrustLevel::Medium,
        description: "openSUSE Tumbleweed — rolling release, OBS repos",
    },
    ContainerSoilTemplate {
        name:        "void",
        image:       "ghcr.io/void-linux/void-linux:latest-full-x86_64",
        manager:     "xbps",
        trust:       TrustLevel::Medium,
        description: "Void Linux latest — runit init, musl or glibc",
    },
    ContainerSoilTemplate {
        name:        "arch",
        image:       "docker.io/library/archlinux:latest",
        manager:     "pacman",
        trust:       TrustLevel::Medium,
        description: "Arch Linux latest — rolling release, official repos only",
    },
    ContainerSoilTemplate {
        name:        "aur",
        image:       "docker.io/library/archlinux:latest",
        manager:     "yay",
        trust:       TrustLevel::Low,
        description: "Arch + AUR — yay helper inside an arch container (installed on enable)",
    },
    ContainerSoilTemplate {
        name:        "gentoo",
        image:       "docker.io/gentoo/stage3:latest",
        manager:     "emerge",
        trust:       TrustLevel::Low,
        description: "Gentoo stage3 — source-based, USE flags, very flexible",
    },
    ContainerSoilTemplate {
        name:        "debian",
        image:       "docker.io/library/debian:stable",
        manager:     "apt",
        trust:       TrustLevel::Medium,
        description: "Debian stable — conservative, rock-solid",
    },
    ContainerSoilTemplate {
        name:        "nixpkgs",
        image:       "docker.io/nixos/nix:latest",
        manager:     "nix",
        trust:       TrustLevel::Medium,
        description: "NixOS / nixpkgs container — reproducible builds, largest package set",
    },
];

// ── Detection ─────────────────────────────────────────────────────────────────

/// Probe PATH for the first traditional (non-supplemental) package manager.
/// Snap and Flatpak are excluded — supplemental, not a distro base PM.
pub fn detect_native() -> Option<NativePm> {
    const CANDIDATES: &[NativePm] = &[
        NativePm::Pacman, NativePm::Apt, NativePm::Dnf, NativePm::Zypper,
        NativePm::Apk,    NativePm::Xbps, NativePm::Emerge, NativePm::Nix,
    ];
    CANDIDATES.iter().copied().find(|pm| binary_in_path(pm.binary()))
}

/// Detect all available package managers (including supplemental: snap, flatpak).
/// Petal is always included — the user is running petal, so by definition it exists.
pub fn detect_all() -> Vec<NativePm> {
    const ALL: &[NativePm] = &[
        NativePm::Pacman, NativePm::Yay, NativePm::Apt, NativePm::Dnf, NativePm::Zypper,
        NativePm::Apk,    NativePm::Xbps, NativePm::Emerge, NativePm::Nix,
        NativePm::Snap,   NativePm::Flatpak,
    ];
    let mut result: Vec<NativePm> = vec![NativePm::Petal];
    result.extend(ALL.iter().copied().filter(|pm| binary_in_path(pm.binary())));
    result
}

/// Return true if `bin` exists as a file somewhere on PATH.
pub fn binary_in_path(bin: &str) -> bool {
    std::env::var_os("PATH")
        .map(|path_var| std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file()))
        .unwrap_or(false)
}
