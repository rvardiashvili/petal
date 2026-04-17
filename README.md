# Petal

**One command to rule them all.**

Petal is a universal package manager for Linux. It doesn't replace your
distro's package manager — it sits on top of all of them and gives you a
single interface to install, search, update, and manage packages from any
source: your native PM, containers running other distros, Flatpak, Snap, Nix,
or fully isolated fenced environments.

---

## The Problem

Linux package management is fragmented. Every distro has its own package
manager with its own commands, its own repos, and its own package names.
If you're on Arch and need a package that only exists in Ubuntu's repos,
you're stuck setting up a container manually. If you want to try an app
without it touching your system, you need to know Podman/Docker incantations.
If you use Flatpak for some things, Snap for others, and pacman for the rest,
you have three separate tools with three separate update cycles and no unified
view of what's installed.

**You shouldn't need to think about where a package comes from.** You should
just install it.

## The Solution

```
petal install firefox        # finds it in pacman, installs natively
petal install telegram       # only in flatpak? installs from there
petal install gerbv          # only in ubuntu? installs in a container, grafts to host
petal fence install signal   # installs in isolation with explicit permissions
petal upgrade --all          # upgrades everything, everywhere, in one command
petal garden                 # TUI dashboard — see everything at a glance
petal sync                   # Detects all the apps you have installed via any other packadge mmanager and keeps track of all in one place
```

Petal auto-detects your system on first run. No configuration needed.

## Install

One-liner (downloads the latest release tarball, installs to `/opt/petal/bin`
with a `/usr/local/bin/petal` symlink):

```sh
curl -sSL https://raw.githubusercontent.com/rvardiashvili/petal/main/install.sh | sudo bash
```

Pin a specific version:

```sh
curl -sSL https://raw.githubusercontent.com/rvardiashvili/petal/main/install.sh | sudo bash -s -- --version 1.0.0
```

Uninstall:

```sh
curl -sSL https://raw.githubusercontent.com/rvardiashvili/petal/main/install.sh | sudo bash -s -- uninstall
```

### From source

```sh
git clone https://github.com/rvardiashvili/petal
cd petal
cargo build --release
sudo install -Dm755 target/release/petal /usr/local/bin/petal
```

Requires Rust 2024 edition. Runtime: optionally Podman/Docker/Distrobox for
container soils and fences.

## Quick Start

```sh
# First run auto-detects your system — nothing to configure
petal sync

# Search for a package across all soils
petal seed firefox

# Install
petal install firefox

# Enable a container soil (e.g. Ubuntu)
petal soil enable ubuntu

# Install something from that container
petal install gerbv --soil ubuntu

# Fence an untrusted app
petal fence install telegram --soil ubuntu --permissions wayland,audio,net

# Open the TUI dashboard
petal garden

# Upgrade everything
petal upgrade --all
```

---
---

## The Garden

Think of your system as a garden. Petal tends it.

![The Garden](docs/garden.png)

### What happens when you run `petal install`

![Install Flow](docs/install-flow.png)

### How it works

1. **Soils** are package sources. Your native PM (pacman, apt, dnf...) is a
   soil. An Ubuntu container is a soil. Flatpak is a soil. Each soil has an
   **adapter script** that translates petal's standard actions (install, remove,
   search, upgrade, etc.) into the soil's native commands.

2. **Waterfall search** — when you `petal install firefox`, petal checks every
   enabled soil in priority order. If it's in your native PM, it installs
   directly. If it's only available in a container soil, it asks you first.

3. **Container soils** run other distros inside Distrobox containers on your
   host. `petal soil enable ubuntu` pulls Ubuntu and sets up Distrobox.
   Packages installed from container soils are **grafted** to the host — the
   binary appears in your `$PATH` and the `.desktop` file shows up in your
   app launcher, as if the package were native.

4. **Fences** are isolated environments for untrusted apps. Each fence is a
   dedicated Podman container with an explicit permission manifest: you
   choose exactly what the app can access (network, display, audio, filesystem
   paths, devices). Permissions are enforced via Podman flags, not trust.

5. **Garden** is a full TUI package manager with 5 panels (soils, plants,
   fences, grafts, audit log), search, filters, and install/remove/upgrade
   actions — all with mouse support.

### Fence isolation model

![Fence Isolation](docs/fence.png)

---

## Commands

| Command | Description |
|---|---|
| `petal install <pkg>` | Install from the best available soil (waterfall) |
| `petal remove <pkg>` | Remove a package |
| `petal upgrade [pkg\|--all]` | Upgrade one or all packages |
| `petal refresh` | Refresh PM databases (no upgrades) |
| `petal seed <query>` | Search all soils |
| `petal info <pkg>` | Show install metadata + PM detail |
| `petal list [--soil X] [--explicit]` | List every installed plant (columnar output) |
| `petal verify [pkg\|--all]` | Check package integrity |
| `petal sync` | Import installed packages into petal's DB |
| `petal stem <soil> <cmd...>` | Passthrough to a soil's bash |
| `petal soil enable\|disable\|list\|rm` | Manage soils |
| `petal fence install\|run\|list\|rm\|upgrade\|info` | Manage fenced apps |
| `petal snapshot create\|list\|restore\|rm\|diff` | Full-system rollback points |
| `petal garden` | TUI dashboard |
| `petal audit [--action X] [--package Y]` | Search the audit log |
| `petal lock <pkg@ver>` | Pin package versions |

---

## Soils

Petal auto-detects native package managers and supplemental sources on first
run:

| Soil | Type | Detected by |
|---|---|---|
| pacman | native | `pacman` in PATH |
| apt | native | `apt-get` in PATH |
| dnf | native | `dnf` in PATH |
| zypper | native | `zypper` in PATH |
| apk | native | `apk` in PATH |
| xbps | native | `xbps-install` in PATH |
| emerge | native | `emerge` in PATH |
| nix | nix | `nix` in PATH |
| snap | native | `snap` in PATH |
| flatpak | flatpak | `flatpak` in PATH |

Container soils are created from templates:

```sh
petal soil enable ubuntu    # pulls docker.io/library/ubuntu:24.04 via distrobox
petal soil enable fedora    # pulls docker.io/library/fedora:latest
petal soil enable alpine    # pulls docker.io/library/alpine:latest
```

Templates for 9 distros are auto-generated in `~/.config/petal/soils.d/examples/`.

---

## Fences

Fences provide per-app isolation with explicit permissions:

```sh
# Interactive permission wizard
petal fence install signal-desktop --soil ubuntu

# Or specify permissions directly
petal fence install obsidian --soil ubuntu --permissions wayland,gpu,home-rw:~/Notes

# Run the fenced app
petal fence run signal-desktop

# List all fenced apps
petal fence list
NAME                 STATUS     SOIL         PERMISSIONS
signal-desktop       running    ubuntu       net, wayland, audio
obsidian             stopped    ubuntu       wayland, gpu, home-rw:~/Notes
```

**Default: zero access.** No network, no display, no home, no devices. Every
capability must be explicitly granted. Permissions are stored in
`~/.config/petal/fences/<app>.toml` and enforced via Podman container flags.

Fences use the same soil infrastructure as regular installs — they reference
an enabled soil by name, use its image and adapter, and get a dedicated
Podman container with the permission manifest layered on top.

---

## Garden TUI

`petal garden` opens a full-screen terminal dashboard:

```
+-- soils (2758 plants) --+-- [pacman] 2381 (1204 explicit) filter:all -----+
| ● pacman  2381   38.2G  |   bash            5.3.9-1    GNU Bourne Again.. |
| ● snap       5    506M  | ↑ firefox         134.0      Fast, Private &..  |
| ● flatpak   16     92K  |   gcc             14.2.1     GNU Compiler Col.. |
| ● ubuntu   357   669MB  |   git             2.47.2     The fast distribu..|
+-- fences (2) -----------+-- grafts (3 active, 0 broken) --+-- audit (30) -+
| ● signal   ubuntu       | ✓ gerbv       [ubuntu] ~/.lo.. | fence install |
|   net, wayland, audio   | ✓ pluma       [fence]  ~/.lo.. | fence run pl..|
| ○ obsidian  ubuntu      | ✓ signal      [fence]  ~/.lo.. | install gerbv |
|   wayland, gpu          |                                 | sync          |
+-------------------------+---------------------------------+---------------+
 [/]find [s]eed [f]ilter [u]pg [U]pgAll [x]rm [R]efr [S]ync [1-5]panel [q]uit
```

- **Mouse support** — click panels, scroll lists
- **Search** (`/`) — filter installed packages across all soils
- **Seed** (`s`) — search for new packages and install from results
- **Filters** (`f`) — cycle: all / explicit / dependencies / upgradable
- **Actions** — `Enter` detail, `u` upgrade, `x` remove, `U` upgrade all
- **Fence actions** — `Enter` run, `x` remove, `u` upgrade

---

## Graphical Frontend

Petal ships with a `garden` TUI, but there's also a full GTK4 graphical
frontend called **[Bloom Garden](https://github.com/bloom-linux/bloom-garden)**
that reads from petal's state (via `petal soil list`, `petal list`, etc.)
and drives it via the CLI:

- Discover page powered by AppStream — real icons, screenshots, descriptions
- Per-app detail views with install-from-any-source dropdown
- Fence permission editor (toggles and filesystem-mount rows, saves to manifest)
- Soils, Snapshots, Updates, and Settings pages
- Polkit password prompts via `pkexec` for operations that need root

Install it from the bloom-linux pacman repo or see its README for manual
installation instructions.

## Snapshots

Every install / remove / upgrade is preceded by a full-system snapshot by
default. Uses btrfs subvolumes when the root filesystem is btrfs; falls back
to compressed tar archives otherwise. Pruned to the most-recent 10 by default.

```sh
petal snapshot list                          # see all rollback points
petal snapshot create pre-kernel-experiment  # named snapshot (never auto-pruned)
petal snapshot restore pre-kernel-experiment # revert the system
petal snapshot diff pre-kernel-experiment    # see what changed since
```

Disable auto-snapshots with `petal snapshot auto off`.

## How Petal Differs From...

| Tool | Petal's advantage |
|---|---|
| **pacman/apt/dnf** | One tool for all of them + cross-distro container packages |
| **Flatpak/Snap** | Unified with native packages, not a parallel universe |
| **Distrobox** | Automatic grafting, waterfall search, permission fencing |
| **Nix/Guix** | Works with your existing system, no NixOS required |
| **Bedrock Linux** | No kernel modification, no strata — just containers + adapters |

---

## Configuration

Everything is auto-generated on first run. Manual tweaking is optional.

| Path | Purpose |
|---|---|
| `~/.config/petal/petal.toml` | Soil priority list + snapshot settings |
| `~/.config/petal/soils.d/*.toml` | Active soil definitions |
| `~/.config/petal/soils.d/examples/*.toml` | Container soil templates |
| `~/.config/petal/fences/*.toml` | Fence permission manifests |
| `~/.local/share/petal/petal.db` | SQLite database (plants, soils, grafts) |
| `~/.local/share/petal/adapters/*.sh` | Adapter scripts (auto-generated) |
| `~/.local/share/petal/audit.log` | Operation audit trail |

---



## License

MIT
