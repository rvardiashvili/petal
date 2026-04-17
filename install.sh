#!/usr/bin/env bash
# petal installer — downloads the latest release from GitHub.
#
# Usage:
#   curl -sSL https://raw.githubusercontent.com/rvardiashvili/petal/main/install.sh | sudo bash
#   curl -sSL .../install.sh | sudo bash -s -- --version 1.0.0
#   sudo ./install.sh                      (from a local clone — same behaviour)
#   sudo ./install.sh uninstall            (remove everything)
#
# Installs to:
#   /opt/petal/bin/petal
#   /opt/petal/share/man/man1/*.1
# Symlinks:
#   /usr/local/bin/petal
#   /usr/local/share/man/man1/petal*.1
#
# Env vars (for testing / mirrors):
#   PETAL_REPO       — github repo (default: rvardiashvili/petal)
#   PETAL_VERSION    — pin to a specific version (default: latest)
#   PETAL_INSECURE=1 — pass -k to curl (use with a self-signed mock server)

set -euo pipefail

REPO="${PETAL_REPO:-rvardiashvili/petal}"
VERSION="${PETAL_VERSION:-}"
PREFIX="/opt/petal"
BIN_LINK="/usr/local/bin/petal"
MAN_DIR="/usr/local/share/man/man1"

CURL_OPTS="-sSfL"
[ "${PETAL_INSECURE:-0}" = "1" ] && CURL_OPTS="$CURL_OPTS -k"

need_root() {
    if [ "$(id -u)" -ne 0 ]; then
        echo "error: this needs root — re-run with sudo" >&2
        exit 1
    fi
}

detect_arch() {
    case "$(uname -m)" in
        x86_64)         echo "x86_64-linux" ;;
        aarch64|arm64)  echo "aarch64-linux" ;;
        *)              echo "error: no prebuilt binary for $(uname -m)" >&2; exit 1 ;;
    esac
}

resolve_version() {
    if [ -n "$VERSION" ]; then
        echo "${VERSION#v}"
        return
    fi
    # Query GitHub API for latest release.
    local api="https://api.github.com/repos/$REPO/releases/latest"
    local json
    json=$(curl $CURL_OPTS --max-time 10 \
        -H "User-Agent: petal-installer" \
        -H "Accept: application/vnd.github+json" \
        "$api") || {
            echo "error: could not reach $api" >&2
            exit 1
        }
    echo "$json" \
        | grep -o '"tag_name"[[:space:]]*:[[:space:]]*"[^"]*"' \
        | head -1 \
        | sed 's/.*"\([^"]*\)"$/\1/' \
        | sed 's/^v//'
}

download_and_install() {
    need_root

    # ── Offline mode (ISO build, airgapped installs) ─────────────────────────
    # When $PETAL_LOCAL_BIN points at an existing binary, skip the whole
    # GitHub download dance and install from the file directly. This is what
    # the Bloom ISO build uses — the release binary is bundled under
    # /usr/local/share/petal/petal and passed in via this env var.
    if [ -n "${PETAL_LOCAL_BIN:-}" ]; then
        if [ ! -x "$PETAL_LOCAL_BIN" ]; then
            echo "error: PETAL_LOCAL_BIN=$PETAL_LOCAL_BIN is not an executable file" >&2
            exit 1
        fi
        echo "==> installing petal (offline, from $PETAL_LOCAL_BIN)"
        install -d "$PREFIX/bin" "$PREFIX/share/man/man1"
        install -m 755 "$PETAL_LOCAL_BIN" "$PREFIX/bin/petal"
        # Optional man pages if a sibling directory was supplied.
        if [ -n "${PETAL_LOCAL_MAN_DIR:-}" ] && [ -d "$PETAL_LOCAL_MAN_DIR" ]; then
            install -m 644 "$PETAL_LOCAL_MAN_DIR"/*.1 "$PREFIX/share/man/man1/" \
                2>/dev/null || true
        fi
        _finalize_install
        return
    fi

    local arch version tarball url tmp
    arch="$(detect_arch)"
    version="$(resolve_version)"
    if [ -z "$version" ]; then
        echo "error: could not resolve a release version" >&2
        exit 1
    fi
    tarball="petal-v$version-$arch.tar.gz"
    url="https://github.com/$REPO/releases/download/v$version/$tarball"

    echo "==> installing petal v$version ($arch)"
    echo "    source: $url"

    tmp=$(mktemp -d)
    trap "rm -rf $tmp" EXIT

    if ! curl $CURL_OPTS --max-time 120 --progress-bar -o "$tmp/petal.tar.gz" "$url"; then
        echo "error: download failed: $url" >&2
        exit 1
    fi

    tar -xzf "$tmp/petal.tar.gz" -C "$tmp"

    # The release workflow stages files inside a subdir named after the
    # tarball (petal-v1.0.0-x86_64-linux/petal), so the binary might be
    # at the top level OR one level down. Find it either way.
    bin_path=""
    for candidate in "$tmp/petal" "$tmp"/*/petal; do
        [ -f "$candidate" ] && bin_path=$candidate && break
    done
    if [ -z "$bin_path" ]; then
        echo "error: tarball missing petal binary" >&2
        echo "  tarball contents:" >&2
        (cd "$tmp" && find . -maxdepth 3 -type f | sed 's/^/    /' >&2)
        exit 1
    fi

    # Find man pages wherever they landed.
    man_dir=""
    for candidate in "$tmp/man" "$tmp"/*/man; do
        [ -d "$candidate" ] && man_dir=$candidate && break
    done

    echo "==> installing files to $PREFIX"
    install -d "$PREFIX/bin" "$PREFIX/share/man/man1"
    install -m 755 "$bin_path" "$PREFIX/bin/petal"
    if [ -n "$man_dir" ]; then
        install -m 644 "$man_dir"/*.1 "$PREFIX/share/man/man1/" 2>/dev/null || true
    fi

    _finalize_install "v$version"
}

# Common post-install steps used by both the online and offline paths.
_finalize_install() {
    local version_suffix="${1:-}"

    echo "==> symlink: $BIN_LINK -> $PREFIX/bin/petal"
    ln -sf "$PREFIX/bin/petal" "$BIN_LINK"

    install -d "$MAN_DIR"
    for page in "$PREFIX/share/man/man1"/*.1; do
        [ -f "$page" ] || continue
        ln -sf "$page" "$MAN_DIR/$(basename "$page")"
    done

    if command -v mandb >/dev/null 2>&1; then
        mandb -q 2>/dev/null || true
    fi

    # Drop a copy of this script inside $PREFIX so uninstall works offline.
    if [ -f "$0" ] && [ "$0" != "$PREFIX/install.sh" ]; then
        cp "$0" "$PREFIX/install.sh" 2>/dev/null || true
        chmod 755 "$PREFIX/install.sh" 2>/dev/null || true
    fi

    echo
    echo "✓ petal ${version_suffix:-installed}"
    echo "  run:  petal --help"
    echo "  docs: man petal"
}

uninstall() {
    need_root
    echo "==> removing $BIN_LINK"
    rm -f "$BIN_LINK"

    echo "==> removing man page symlinks"
    for page in "$MAN_DIR"/petal*.1; do
        [ -L "$page" ] || continue
        rm -f "$page"
    done

    if [ -d "$PREFIX" ]; then
        echo "==> removing $PREFIX"
        rm -rf "$PREFIX"
    fi

    command -v mandb >/dev/null 2>&1 && mandb -q 2>/dev/null || true

    echo "✓ petal uninstalled"
    echo "  user config preserved at:"
    echo "    ~/.config/petal/"
    echo "    ~/.local/share/petal/"
}

# Parse args — support "uninstall" subcommand and "--version X.Y.Z".
action="install"
while [ $# -gt 0 ]; do
    case "$1" in
        install)       action="install" ;;
        uninstall)     action="uninstall" ;;
        --version)     shift; VERSION="$1" ;;
        --version=*)   VERSION="${1#--version=}" ;;
        -h|--help)
            head -n 20 "$0" | sed -n '2,20p' | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *) echo "unknown arg: $1" >&2; exit 1 ;;
    esac
    shift
done

case "$action" in
    install)   download_and_install ;;
    uninstall) uninstall ;;
esac
