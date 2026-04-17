#!/usr/bin/env bash
# Test harness: simulate github.com locally so petal self-update can be
# exercised without pushing real tags.
#
# Subcommands:
#   setup                 generate self-signed cert, add hosts entries (needs sudo)
#   teardown              remove hosts entries + cert (needs sudo)
#   release <version>     build target/release/petal, package it as a release
#                          tarball, wire up latest.json
#   serve                 run the mock HTTPS server on :443 (needs sudo for :443)
#   status                show current hosts entries + latest.json
#
# Typical workflow:
#   1. sudo ./test/local-github.sh setup           # one time
#   2. ./test/local-github.sh release 1.0.1        # build a fake "new" release
#   3. sudo ./test/local-github.sh serve           # start the mock server
#   4. (in another terminal) petal refresh / petal upgrade petal
#   5. sudo ./test/local-github.sh teardown        # when done

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
CERT_DIR="$SCRIPT_DIR/certs"
RELEASES_DIR="$SCRIPT_DIR/releases"
HOSTS_MARKER="# petal-mock-github"
HOSTS_ENTRIES="127.0.0.1 api.github.com
127.0.0.1 github.com
127.0.0.1 raw.githubusercontent.com"

need_root() {
    if [ "$(id -u)" -ne 0 ]; then
        echo "error: '$1' needs root. re-run with sudo." >&2
        exit 1
    fi
}

ensure_dirs() {
    mkdir -p "$CERT_DIR" "$RELEASES_DIR"
}

setup_certs() {
    if [ -f "$CERT_DIR/server.crt" ] && [ -f "$CERT_DIR/server.key" ]; then
        echo "cert already exists at $CERT_DIR"
        return
    fi
    echo "==> generating self-signed cert for github.com + api.github.com"
    openssl req -x509 -newkey rsa:2048 -sha256 -days 365 \
        -nodes -keyout "$CERT_DIR/server.key" -out "$CERT_DIR/server.crt" \
        -subj "/CN=github.com" \
        -addext "subjectAltName=DNS:github.com,DNS:api.github.com,DNS:raw.githubusercontent.com" \
        2>/dev/null
    echo "==> trusting cert system-wide (Arch: /etc/ca-certificates/trust-source/anchors)"
    if [ -d /etc/ca-certificates/trust-source/anchors ]; then
        cp "$CERT_DIR/server.crt" /etc/ca-certificates/trust-source/anchors/petal-mock-github.crt
        update-ca-trust 2>/dev/null || true
    elif [ -d /usr/local/share/ca-certificates ]; then
        cp "$CERT_DIR/server.crt" /usr/local/share/ca-certificates/petal-mock-github.crt
        update-ca-certificates 2>/dev/null || true
    else
        echo "warning: no known CA trust dir; curl will need --cacert or -k" >&2
    fi
}

add_hosts() {
    if grep -q "$HOSTS_MARKER" /etc/hosts; then
        echo "/etc/hosts already patched"
        return
    fi
    echo "==> patching /etc/hosts"
    {
        echo ""
        echo "$HOSTS_MARKER"
        echo "$HOSTS_ENTRIES"
    } >> /etc/hosts
}

remove_hosts() {
    if ! grep -q "$HOSTS_MARKER" /etc/hosts; then
        echo "/etc/hosts has no mock entries"
        return
    fi
    echo "==> removing mock entries from /etc/hosts"
    # Delete the marker line and the three following entries.
    sed -i "/$HOSTS_MARKER/,+3d" /etc/hosts
    # Drop the blank line before the marker if it left one.
    sed -i '/./,$!d' /etc/hosts
}

remove_trust() {
    if [ -f /etc/ca-certificates/trust-source/anchors/petal-mock-github.crt ]; then
        rm -f /etc/ca-certificates/trust-source/anchors/petal-mock-github.crt
        update-ca-trust 2>/dev/null || true
    fi
    if [ -f /usr/local/share/ca-certificates/petal-mock-github.crt ]; then
        rm -f /usr/local/share/ca-certificates/petal-mock-github.crt
        update-ca-certificates 2>/dev/null || true
    fi
}

cmd_setup() {
    need_root setup
    ensure_dirs
    setup_certs
    add_hosts
    echo
    echo "setup complete. next steps:"
    echo "  ./test/local-github.sh release <version>"
    echo "  sudo ./test/local-github.sh serve"
}

cmd_teardown() {
    need_root teardown
    remove_hosts
    remove_trust
    rm -rf "$CERT_DIR"
    echo "teardown complete (releases/ left intact for reuse)"
}

cmd_release() {
    local version="${1:?usage: release <version> (e.g. 1.0.1)}"
    ensure_dirs

    # Temporarily bump Cargo.toml's version so the compiled binary reports
    # the right version (env!("CARGO_PKG_VERSION") baked in at compile time).
    local cargo_toml="$PROJECT_DIR/Cargo.toml"
    local orig_version
    orig_version=$(grep -m1 '^version = "' "$cargo_toml" | sed 's/.*"\([^"]*\)".*/\1/')
    echo "==> patching Cargo.toml: $orig_version → $version"
    sed -i "0,/^version = \"[^\"]*\"/s//version = \"$version\"/" "$cargo_toml"
    # Always restore on exit, even if build fails.
    trap "sed -i \"0,/^version = \\\"[^\\\"]*\\\"/s//version = \\\"$orig_version\\\"/\" \"$cargo_toml\"" EXIT

    echo "==> building release binary + man pages"
    (cd "$PROJECT_DIR" && cargo build --release --bin petal --bin petal-mangen)
    local mangen="$PROJECT_DIR/target/release/petal-mangen"
    local bin="$PROJECT_DIR/target/release/petal"

    local stage="$RELEASES_DIR/stage-$version"
    rm -rf "$stage"
    mkdir -p "$stage/man"
    cp "$bin" "$stage/petal"
    "$mangen" "$stage/man" >/dev/null

    local arch
    case "$(uname -m)" in
        x86_64) arch="x86_64-linux" ;;
        aarch64|arm64) arch="aarch64-linux" ;;
        *) arch="$(uname -m)-linux" ;;
    esac
    local tarball="petal-v$version-$arch.tar.gz"
    (cd "$stage" && tar -czf "$RELEASES_DIR/$tarball" petal man)
    rm -rf "$stage"

    echo "==> writing latest.json"
    cat > "$RELEASES_DIR/latest.json" <<EOF
{
  "tag_name": "v$version",
  "name": "petal v$version",
  "draft": false,
  "prerelease": false,
  "assets": [
    {
      "name": "$tarball",
      "browser_download_url": "https://github.com/rvardiashvili/petal/releases/download/v$version/$tarball",
      "content_type": "application/gzip"
    }
  ]
}
EOF
    echo "release $version ready: $RELEASES_DIR/$tarball"
}

cmd_serve() {
    need_root serve
    ensure_dirs
    if [ ! -f "$CERT_DIR/server.crt" ]; then
        echo "error: no cert — run 'sudo ./test/local-github.sh setup' first" >&2
        exit 1
    fi
    exec python3 "$SCRIPT_DIR/mock-github.py" \
        --cert "$CERT_DIR/server.crt" \
        --key "$CERT_DIR/server.key"
}

cmd_status() {
    echo "== /etc/hosts =="
    grep -A2 "$HOSTS_MARKER" /etc/hosts 2>/dev/null || echo "(no mock entries)"
    echo
    echo "== cert =="
    if [ -f "$CERT_DIR/server.crt" ]; then
        openssl x509 -in "$CERT_DIR/server.crt" -noout -subject -dates -ext subjectAltName 2>/dev/null
    else
        echo "(no cert)"
    fi
    echo
    echo "== latest.json =="
    if [ -f "$RELEASES_DIR/latest.json" ]; then
        cat "$RELEASES_DIR/latest.json"
    else
        echo "(no release configured)"
    fi
    echo
    echo "== tarballs =="
    ls -la "$RELEASES_DIR"/*.tar.gz 2>/dev/null || echo "(none)"
}

case "${1:-help}" in
    setup)     cmd_setup ;;
    teardown)  cmd_teardown ;;
    release)   shift; cmd_release "$@" ;;
    serve)     cmd_serve ;;
    status)    cmd_status ;;
    *)
        head -n 25 "$0" | sed -n '1,25p'
        exit 1
        ;;
esac
