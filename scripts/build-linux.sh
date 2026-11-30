#!/usr/bin/env bash
# Rootless Linux x86_64 release executable, .deb, and .AppImage build script.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

source "$SCRIPT_DIR/linux-dev-env.sh"

export CARGO_PROFILE_RELEASE_DEBUG=0
export NO_STRIP=true
export APPIMAGE_EXTRACT_AND_RUN=1

echo "==> Building Linux x86_64 release executable, .deb, and .AppImage..."
./node_modules/.bin/tauri build --bundles deb,appimage
