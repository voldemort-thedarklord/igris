#!/usr/bin/env bash
# Rootless Linux dev environment setup for Tauri v2 (webkit2gtk-4.1 + libsoup-3.0)
# and whisper-rs-sys (libclang + CMake policy).
# Extracts Ubuntu -dev packages into ~/.local/devsys/root without sudo and exports env vars.

set -euo pipefail

DEVSYS="$HOME/.local/devsys"
ROOT="$DEVSYS/root"

setup_devsys() (
  mkdir -p "$DEVSYS/debs" "$ROOT"
  cd "$DEVSYS/debs"
  apt-get download \
    libwebkit2gtk-4.1-dev \
    libjavascriptcoregtk-4.1-dev \
    libsoup-3.0-dev \
    libsqlite3-dev \
    libpsl-dev \
    libkrb5-dev \
    krb5-multidev \
    libnghttp2-dev

  for deb in *.deb; do
    dpkg-deb -x "$deb" "$ROOT"
  done

  # Rewrite pkg-config prefix to point at our extracted sysroot
  find "$ROOT" -name "*.pc" -exec sed -i "s|^prefix=/usr|prefix=$ROOT/usr|g" {} +

  # Point .so dev symlinks at the system runtime libraries in /usr/lib/x86_64-linux-gnu
  LIBDIR="$ROOT/usr/lib/x86_64-linux-gnu"
  mkdir -p "$LIBDIR"
  for target in \
    "libwebkit2gtk-4.1.so:/usr/lib/x86_64-linux-gnu/libwebkit2gtk-4.1.so.0" \
    "libjavascriptcoregtk-4.1.so:/usr/lib/x86_64-linux-gnu/libjavascriptcoregtk-4.1.so.0" \
    "libsoup-3.0.so:/usr/lib/x86_64-linux-gnu/libsoup-3.0.so.0"
  do
    link_name="${target%%:*}"
    real_lib="${target#*:}"
    if [ -e "$real_lib" ]; then
      ln -sf "$real_lib" "$LIBDIR/$link_name"
    fi
  done
)

if [ ! -e "$ROOT/usr/lib/x86_64-linux-gnu/pkgconfig/sqlite3.pc" ]; then
  setup_devsys
fi

# Ensure unversioned libclang.so symlink points to the C API libclang-<ver>.so (not libclang-cpp)
LIBDIR="$ROOT/usr/lib/x86_64-linux-gnu"
mkdir -p "$LIBDIR"
REAL_LIBCLANG=$(find /usr/lib/x86_64-linux-gnu /usr/lib/llvm-*/lib -maxdepth 1 -name 'libclang-[0-9]*.so*' 2>/dev/null | head -n 1 || true)
if [ -n "${REAL_LIBCLANG:-}" ] && [ -e "$REAL_LIBCLANG" ]; then
  ln -sf "$REAL_LIBCLANG" "$LIBDIR/libclang.so"
fi

# Ensure ayatana-appindicator3-0.1.pc is available for `tauri build` tray/appindicator lookup
APPIND_PC="$LIBDIR/pkgconfig/ayatana-appindicator3-0.1.pc"
if [ ! -f "$APPIND_PC" ]; then
  mkdir -p "$DEVSYS/debs"
  (
    cd "$DEVSYS/debs"
    apt-get download libayatana-appindicator3-dev
    dpkg-deb -x libayatana-appindicator3-dev_*.deb "$ROOT"
  )
  sed -i "s|^prefix=/usr|prefix=$ROOT/usr|g" "$APPIND_PC"
  sed -i '/^Requires:/d' "$APPIND_PC"
fi

export PKG_CONFIG_PATH="$ROOT/usr/lib/x86_64-linux-gnu/pkgconfig:$ROOT/usr/share/pkgconfig:${PKG_CONFIG_PATH:-}"
export LIBRARY_PATH="$ROOT/usr/lib/x86_64-linux-gnu:${LIBRARY_PATH:-}"
export CPATH="$ROOT/usr/include:${CPATH:-}"
export LIBCLANG_PATH="$LIBDIR"
export CMAKE_POLICY_VERSION_MINIMUM="3.5"
