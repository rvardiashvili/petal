// Embedded adapter script content.
//
// Each script follows the spec convention:
//   $1 = action  (install | remove | search | list-installed | update | info | verify)
//   $2 = package (where applicable)
//
// Scripts are written to ~/.local/share/petal/adapters/<manager>.sh when
// neither the system path (/usr/share/petal/adapters/) nor the user path
// already has one.

use std::path::PathBuf;

// ── Path helpers ──────────────────────────────────────────────────────────────

/// System-wide adapter directory (set during package installation).
pub fn system_adapters_dir() -> PathBuf {
    PathBuf::from("/usr/share/petal/adapters")
}

/// User-local adapter directory (written by petal on first run).
pub fn user_adapters_dir() -> PathBuf {
    let base = std::env::var("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            let home = std::env::var("HOME").expect("HOME not set");
            PathBuf::from(home).join(".local/share")
        });
    base.join("petal/adapters")
}

/// Find an existing adapter script for `manager`, checking system then user dir.
pub fn find_script(manager: &str) -> Option<PathBuf> {
    let filename = format!("{manager}.sh");
    let sys = system_adapters_dir().join(&filename);
    if sys.exists() { return Some(sys); }
    let user = user_adapters_dir().join(&filename);
    if user.exists() { return Some(user); }
    None
}

/// Current version tag embedded in every generated adapter script.
/// Bump this when the templates change to force regeneration.
const ADAPTER_VERSION: &str = "# petal-adapter v1";

/// Return the path to an adapter script for `manager`, generating (or
/// upgrading) it in the user adapters dir if needed.
pub fn ensure_adapter(manager: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    // System-installed scripts are never overwritten.
    let sys = system_adapters_dir().join(format!("{manager}.sh"));
    if sys.exists() { return Ok(sys); }

    let dir  = user_adapters_dir();
    let path = dir.join(format!("{manager}.sh"));

    let needs_write = if path.exists() {
        // Regenerate if the existing script has an older version tag.
        let existing = std::fs::read_to_string(&path).unwrap_or_default();
        !existing.contains(ADAPTER_VERSION)
    } else {
        true
    };

    if needs_write {
        let content = script_content(manager)
            .ok_or_else(|| format!("no built-in adapter for manager '{manager}'"))?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&path, content)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))?;
        }
    }

    Ok(path)
}

/// All manager names that have a built-in adapter template.
pub const ALL_MANAGERS: &[&str] = &[
    "pacman", "yay", "apt", "dnf", "zypper", "apk",
    "xbps", "emerge", "nix", "snap", "flatpak",
    "petal-self",
];

/// Ensure adapters exist for every manager in the list.
pub fn ensure_all(managers: &[&str]) {
    for &m in managers {
        if let Err(e) = ensure_adapter(m) {
            eprintln!("warning: could not generate adapter for '{m}': {e}");
        }
    }
}

/// Generate adapters for ALL known managers regardless of what is detected.
/// This means container soils can immediately use their adapter even when
/// the host doesn't have that package manager installed natively.
pub fn ensure_all_known() {
    ensure_all(ALL_MANAGERS);
}

// ── Script content ────────────────────────────────────────────────────────────

pub fn script_content(manager: &str) -> Option<&'static str> {
    match manager {
        "pacman"     => Some(PACMAN),
        "yay"        => Some(YAY),
        "apt"        => Some(APT),
        "dnf"        => Some(DNF),
        "zypper"     => Some(ZYPPER),
        "apk"        => Some(APK),
        "xbps"       => Some(XBPS),
        "emerge"     => Some(EMERGE),
        "nix"        => Some(NIX),
        "snap"       => Some(SNAP),
        "flatpak"    => Some(FLATPAK),
        "petal-self" => Some(PETAL_SELF),
        _            => None,
    }
}

// All scripts use a SUDO preamble: if running as root (e.g. in a container
// started as root), no sudo. Otherwise, use sudo for privileged operations.
// Search, list-installed, and info never need sudo.

const PACMAN: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
# petal adapter: pacman (Arch Linux)
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
YES=; [ "$PETAL_YES" = "1" ] && YES="--noconfirm"
case "$1" in
  install)          $SUDO pacman -S $YES "$2" ;;
  remove)           $SUDO pacman -R $YES "$2" ;;
  search)           pacman -Ss "$2" ;;
  list-installed)   pacman -Q ;;
  list-upgradable)  pacman -Qu 2>/dev/null ;;
  update)           $SUDO pacman -Syu $YES ;;
  refresh)          $SUDO pacman -Sy ;;
  info)             pacman -Si "$2" ;;
  verify)           pacman -Qk "$2" ;;
  disk-usage)       LC_ALL=C pacman -Qi | awk '/^Installed Size/{v=$4;u=$5; if(u~/GiB/)s+=v*1073741824; else if(u~/MiB/)s+=v*1048576; else if(u~/KiB/)s+=v*1024; else s+=v} END{if(s>1073741824)printf "%.1fG\n",s/1073741824; else printf "%.0fM\n",s/1048576}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const YAY: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
# petal adapter: yay (Arch AUR helper)
# yay is pacman-compatible and ALWAYS runs as a regular user; it invokes sudo
# internally for privileged operations. Never run yay as root.
YES=; [ "$PETAL_YES" = "1" ] && YES="--noconfirm"
case "$1" in
  install)          yay -S $YES "$2" ;;
  remove)           yay -R $YES "$2" ;;
  search)           yay -Ss "$2" ;;
  list-installed)   yay -Q ;;
  list-upgradable)  yay -Qu 2>/dev/null ;;
  update)           yay -Syu $YES ;;
  refresh)          yay -Sy ;;
  info)             yay -Si "$2" ;;
  verify)           yay -Qk "$2" ;;
  disk-usage)       LC_ALL=C pacman -Qi | awk '/^Installed Size/{v=$4;u=$5; if(u~/GiB/)s+=v*1073741824; else if(u~/MiB/)s+=v*1048576; else if(u~/KiB/)s+=v*1024; else s+=v} END{if(s>1073741824)printf "%.1fG\n",s/1073741824; else printf "%.0fM\n",s/1048576}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const APT: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
# petal adapter: apt (Debian / Ubuntu)
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
YES=; [ "$PETAL_YES" = "1" ] && YES="-y"
case "$1" in
  install)          $SUDO apt-get install $YES "$2" ;;
  remove)           $SUDO apt-get remove $YES "$2" ;;
  search)           apt-cache search "$2" ;;
  list-installed)   dpkg-query -W -f='${Package}\t${Version}\t${binary:Summary}\n' ;;
  list-upgradable)  apt list --upgradable 2>/dev/null | tail -n +2 | cut -d/ -f1 ;;
  update)           $SUDO apt-get update && $SUDO apt-get upgrade $YES ;;
  refresh)          $SUDO apt-get update ;;
  info)             apt-cache show "$2" ;;
  verify)           dpkg --verify "$2" ;;
  disk-usage)       dpkg-query -W --showformat='${Installed-Size}\n' | awk '{s+=$1} END{if(s>1048576)printf "%.1fG\n",s/1048576; else printf "%.0fM\n",s/1024}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const DNF: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
YES=; [ "$PETAL_YES" = "1" ] && YES="-y"
case "$1" in
  install)          $SUDO dnf install $YES "$2" ;;
  remove)           $SUDO dnf remove $YES "$2" ;;
  search)           dnf search "$2" ;;
  list-installed)   rpm -qa --queryformat '%{NAME}\t%{VERSION}-%{RELEASE}\t%{SUMMARY}\n' ;;
  list-upgradable)  dnf check-update --color=never 2>/dev/null | awk 'NF>=3{print $1}' ;;
  update)           $SUDO dnf upgrade $YES ;;
  refresh)          $SUDO dnf makecache ;;
  info)             dnf info "$2" ;;
  verify)           rpm -V "$2" ;;
  disk-usage)       rpm -qa --queryformat '%{SIZE}\n' | awk '{s+=$1} END{if(s>1073741824)printf "%.1fG\n",s/1073741824; else printf "%.0fM\n",s/1048576}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const ZYPPER: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
YES=; [ "$PETAL_YES" = "1" ] && YES="-y"
case "$1" in
  install)          $SUDO zypper install $YES "$2" ;;
  remove)           $SUDO zypper remove $YES "$2" ;;
  search)           zypper search "$2" ;;
  list-installed)   zypper --no-color packages --installed-only ;;
  list-upgradable)  zypper list-updates 2>/dev/null | awk -F'|' '/^v/{print $3}' ;;
  update)           $SUDO zypper update $YES ;;
  refresh)          $SUDO zypper refresh ;;
  info)             zypper info "$2" ;;
  verify)           rpm -V "$2" ;;
  disk-usage)       rpm -qa --queryformat '%{SIZE}\n' | awk '{s+=$1} END{if(s>1073741824)printf "%.1fG\n",s/1073741824; else printf "%.0fM\n",s/1048576}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const APK: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
# apk auto-confirms; no --yes needed.
case "$1" in
  install)          $SUDO apk add "$2" ;;
  remove)           $SUDO apk del "$2" ;;
  search)           apk search "$2" ;;
  list-installed)   apk info -v ;;
  list-upgradable)  apk version -l '<' 2>/dev/null | awk 'NR>1{print $1}' ;;
  update)           $SUDO apk upgrade ;;
  refresh)          $SUDO apk update ;;
  info)             apk info "$2" ;;
  verify)           apk verify "$2" ;;
  disk-usage)       apk info -s 2>/dev/null | awk '/^[0-9]/{s+=$1} END{printf "%.0fM\n",s/1048576}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const XBPS: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
YES=; [ "$PETAL_YES" = "1" ] && YES="-y"
case "$1" in
  install)          $SUDO xbps-install $YES "$2" ;;
  remove)           $SUDO xbps-remove $YES "$2" ;;
  search)           xbps-query -Rs "$2" ;;
  list-installed)   xbps-query -l ;;
  list-upgradable)  xbps-install -Sun 2>/dev/null | awk '{print $1}' ;;
  update)           $SUDO xbps-install -Su ;;
  refresh)          $SUDO xbps-install -S ;;
  info)             xbps-query -R "$2" ;;
  verify)           xbps-pkgdb "$2" ;;
  disk-usage)       xbps-query -l | wc -l | awk '{printf "%d pkgs\n",$1}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const EMERGE: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
case "$1" in
  install)          $SUDO emerge "$2" ;;
  remove)           $SUDO emerge --depclean "$2" ;;
  search)           emerge --search "$2" ;;
  list-installed)   qlist -Iv ;;
  list-upgradable)  emerge -uDNp @world 2>/dev/null | grep '^\[' | awk '{print $4}' ;;
  update)           $SUDO emerge --update --deep @world ;;
  refresh)          $SUDO emerge --sync ;;
  info)             emerge --info "$2" ;;
  verify)           equery check "$2" ;;
  disk-usage)       qsize -a 2>/dev/null | tail -1 ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const NIX: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
case "$1" in
  install)          nix-env -iA "nixpkgs.$2" ;;
  remove)           nix-env -e "$2" ;;
  search)           nix search nixpkgs "$2" ;;
  list-installed)   nix-env -q --out-path ;;
  list-upgradable)  nix-env -u --dry-run 2>&1 | grep 'upgrading' | awk '{print $2}' ;;
  update)           nix-env -u '*' ;;
  refresh)          nix-channel --update ;;
  info)             nix-env -qaA "nixpkgs.$2" --description ;;
  verify)           nix-store --verify --check-contents ;;
  disk-usage)       nix-store --gc --print-dead 2>/dev/null | wc -l | awk '{printf "%d paths\n",$1}' ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const SNAP: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
# snap has no --yes flag; it auto-confirms by design.
case "$1" in
  install)          $SUDO snap install "$2" ;;
  remove)           $SUDO snap remove "$2" ;;
  search)           snap find "$2" ;;
  list-installed)   snap list ;;
  list-upgradable)  snap refresh --list 2>/dev/null | tail -n +2 | awk '{print $1}' ;;
  update)           $SUDO snap refresh ;;
  refresh)          true ;;
  info)             snap info "$2" ;;
  verify)           snap check-snapshot ;;
  disk-usage)       du -sh /var/lib/snapd/snaps/ 2>/dev/null | cut -f1 ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

const FLATPAK: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
YES=; [ "$PETAL_YES" = "1" ] && YES="-y"
case "$1" in
  install)          flatpak install $YES "$2" ;;
  remove)           flatpak uninstall $YES "$2" ;;
  search)           flatpak search "$2" ;;
  list-installed)   flatpak list --columns=application,version,name ;;
  list-upgradable)  flatpak remote-ls --updates --columns=application 2>/dev/null ;;
  update)           flatpak update $YES ;;
  refresh)          flatpak update --appstream ;;
  info)             flatpak info "$2" ;;
  verify)           flatpak repair --user ;;
  disk-usage)       du -sh ~/.local/share/flatpak/ 2>/dev/null | cut -f1 ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;

// Petal managing itself — fetches releases from GitHub, installs into /opt/petal.
// Requires sudo for install/update (writes to /opt/petal/bin/petal).
const PETAL_SELF: &str = r#"#!/usr/bin/env sh
# petal-adapter v1
# petal adapter: petal itself (self-update via GitHub releases)
#
# Treats the petal binary as a package. `petal refresh` pings GitHub;
# `petal upgrade petal` (or `petal upgrade --all`) pulls a new release.

REPO="rvardiashvili/petal"
API="https://api.github.com/repos/$REPO/releases/latest"
PREFIX="/opt/petal"
CACHE_DIR="${XDG_CACHE_HOME:-$HOME/.cache}/petal"
CACHE_FILE="$CACHE_DIR/latest-release"
CACHE_TTL=3600  # seconds

current_version() {
    # Prefer the explicit version set by the petal binary that invoked us.
    # Fall back to probing `petal --version` from PATH for standalone invocations.
    if [ -n "$PETAL_SELF_VERSION" ]; then
        printf '%s' "$PETAL_SELF_VERSION"
        return
    fi
    petal --version 2>/dev/null | awk '{print $2}'
}

fetch_latest_tag() {
    # Use cached result if fresh.
    mkdir -p "$CACHE_DIR" 2>/dev/null
    if [ -f "$CACHE_FILE" ]; then
        age=$(( $(date +%s) - $(stat -c %Y "$CACHE_FILE" 2>/dev/null || echo 0) ))
        if [ "$age" -lt "$CACHE_TTL" ]; then
            cat "$CACHE_FILE"; return 0
        fi
    fi
    tag=$(CURL_OPTS=""
    [ "$PETAL_INSECURE" = "1" ] && CURL_OPTS="-k"
    curl $CURL_OPTS -sSfL --max-time 5 \
        -H "User-Agent: petal-self-update" \
        -H "Accept: application/vnd.github+json" \
        "$API" 2>/dev/null \
        | grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' \
        | sed 's/.*"\([^"]*\)"$/\1/' \
        | sed 's/^v//')
    [ -n "$tag" ] && printf '%s' "$tag" > "$CACHE_FILE"
    printf '%s' "$tag"
}

arch_suffix() {
    case "$(uname -m)" in
        x86_64)  echo "x86_64-linux" ;;
        aarch64|arm64) echo "aarch64-linux" ;;
        *) echo "unknown" ;;
    esac
}

version_is_newer() {
    # $1 > $2 (semver). Returns 0 if newer.
    [ "$1" = "$2" ] && return 1
    [ -z "$1" ] && return 1
    newest=$(printf '%s\n%s\n' "$1" "$2" | sort -V | tail -1)
    [ "$newest" = "$1" ]
}

do_update() {
    SUDO=; [ "$(id -u)" != "0" ] && SUDO=sudo
    cur=$(current_version)
    rm -f "$CACHE_FILE"  # force fresh lookup
    latest=$(fetch_latest_tag)
    if [ -z "$latest" ]; then
        echo "error: could not reach github.com/$REPO releases" >&2
        return 1
    fi
    if ! version_is_newer "$latest" "$cur"; then
        echo "petal is up to date ($cur)"
        return 0
    fi
    arch=$(arch_suffix)
    if [ "$arch" = "unknown" ]; then
        echo "error: no prebuilt binary for $(uname -m)" >&2
        return 1
    fi
    url="https://github.com/$REPO/releases/download/v$latest/petal-v$latest-$arch.tar.gz"
    tmp=$(mktemp -d)
    trap "rm -rf $tmp" EXIT
    echo "downloading petal $latest for $arch ..."
    DL_OPTS=""
    [ "$PETAL_INSECURE" = "1" ] && DL_OPTS="-k"
    if ! curl $DL_OPTS -fL --progress-bar -o "$tmp/petal.tar.gz" "$url"; then
        echo "error: download failed" >&2
        return 1
    fi
    if ! tar -xzf "$tmp/petal.tar.gz" -C "$tmp"; then
        echo "error: extract failed" >&2
        return 1
    fi
    if [ ! -f "$tmp/petal" ]; then
        echo "error: tarball missing petal binary" >&2
        return 1
    fi
    $SUDO install -m 755 "$tmp/petal" "$PREFIX/bin/petal" || return 1
    if [ -d "$tmp/man" ]; then
        $SUDO install -d "$PREFIX/share/man/man1"
        $SUDO install -m 644 "$tmp"/man/*.1 "$PREFIX/share/man/man1/" 2>/dev/null
        command -v mandb >/dev/null 2>&1 && $SUDO mandb -q 2>/dev/null
    fi
    echo "updated petal $cur → $latest"
}

case "$1" in
  install|update)   do_update ;;
  remove)
    echo "cannot uninstall petal from within petal" >&2
    echo "run: sudo /opt/petal/install.sh uninstall" >&2
    exit 1
    ;;
  search)
    q=$(echo "$2" | tr '[:upper:]' '[:lower:]')
    [ "$q" = "petal" ] || [ -z "$q" ] || exit 0
    latest=$(fetch_latest_tag)
    [ -n "$latest" ] && echo "petal $latest — Distro-agnostic package management layer"
    ;;
  list-installed)
    cur=$(current_version)
    [ -n "$cur" ] && printf 'petal\t%s\tDistro-agnostic package management layer\n' "$cur"
    ;;
  list-upgradable)
    latest=$(fetch_latest_tag)
    cur=$(current_version)
    [ -n "$latest" ] && version_is_newer "$latest" "$cur" && echo "petal"
    ;;
  refresh)
    rm -f "$CACHE_FILE"
    fetch_latest_tag >/dev/null
    ;;
  info)
    cur=$(current_version)
    latest=$(fetch_latest_tag)
    echo "petal"
    echo "  current version: ${cur:-unknown}"
    echo "  latest release:  ${latest:-unknown}"
    echo "  repository:      https://github.com/$REPO"
    if [ -n "$latest" ] && version_is_newer "$latest" "$cur"; then
        echo "  status:          UPDATE AVAILABLE — run 'petal upgrade petal'"
    else
        echo "  status:          up to date"
    fi
    ;;
  verify)
    if [ -x "$PREFIX/bin/petal" ]; then
        echo "ok: $PREFIX/bin/petal"
    else
        echo "warning: $PREFIX/bin/petal not found (installed elsewhere?)" >&2
    fi
    ;;
  disk-usage)
    [ -d "$PREFIX" ] && du -sh "$PREFIX" 2>/dev/null | cut -f1 || echo "—"
    ;;
  *) echo "petal-adapter: unknown action '$1'" >&2; exit 1 ;;
esac
"#;
