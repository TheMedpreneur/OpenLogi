#!/usr/bin/env bash
# Build, sign, install, and verify OpenLogi v0.9.x + Loupedeck Console locally on macOS.
#
#   scripts/install-local-mac.sh              # tests + build + sign + install + verify
#   scripts/install-local-mac.sh --skip-tests # skip unit test gate
set -euo pipefail

IDENTITY="${OPENLOGI_LOCAL_IDENTITY:-Apple Development: Shane Grindle (8ADVFPZXXQ)}"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$REPO/target}"
APP_SRC="$CARGO_TARGET_DIR/release/bundle/osx/OpenLogi.app"
APP_DST="/Applications/OpenLogi.app"
APP_NEW="/Applications/OpenLogi.app.new"
CONFIG="$HOME/.config/openlogi/config.toml"
BACKUP_DIR="/Volumes/MacStudio/Applications/OpenLogi/_backups/install-$(date +%Y%m%d-%H%M%S)"
SERVICE="gui/$(id -u)/org.openlogi.agent.service"
SKIP_TESTS=0
if [[ "${1:-}" == "--skip-tests" ]]; then SKIP_TESTS=1; fi

step() { printf '\n==> %s\n' "$*"; }
die()  { printf '\n✗ FAILED: %s\n' "$*" >&2; exit 1; }

step "preflight"
security find-identity -v -p codesigning | grep -qF "$IDENTITY" \
  || die "signing identity not found: $IDENTITY"
command -v cargo-bundle >/dev/null || die "cargo-bundle missing: cargo install cargo-bundle"

if [[ -f "$CONFIG" ]]; then
  mkdir -p "$BACKUP_DIR"
  cp -p "$CONFIG" "$BACKUP_DIR/config.toml"
  echo "Backed up $CONFIG -> $BACKUP_DIR/config.toml"
fi

if (( SKIP_TESTS == 0 )); then
  step "tests"
  (cd "$REPO" && cargo test -q -p openlogi-console -p openlogi-core -p openlogi-ipc \
      -p openlogi-agent -p openlogi-cli) || die "tests failed — nothing was installed"
fi

step "bundle (production identity)"
(cd "$REPO" && cargo run -q -p xtask -- macos bundle --channel production) \
  || die "bundle build failed"
[[ -d "$APP_SRC" ]] || die "bundle not found at $APP_SRC"

step "codesign with $IDENTITY"
codesign --force --deep --options runtime -s "$IDENTITY" "$APP_SRC" \
  || die "codesign failed"

step "stage & swap $APP_DST"
rm -rf "$APP_NEW"
ditto "$APP_SRC" "$APP_NEW"
pkill -x openlogi-desktop 2>/dev/null || true
pkill -x openlogi-overlay 2>/dev/null || true
pkill -x openlogi-agent 2>/dev/null || true
sleep 1
if [[ -d "$APP_DST" ]]; then
  mv "$APP_DST" "$BACKUP_DIR/OpenLogi.app.prev"
fi
mv "$APP_NEW" "$APP_DST"
launchctl kickstart -k "$SERVICE" 2>/dev/null || true
open "$APP_DST"
echo "Installed and launched $APP_DST (backup at $BACKUP_DIR)."
