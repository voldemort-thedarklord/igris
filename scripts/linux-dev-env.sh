#!/usr/bin/env bash
# Rootless Linux dev environment setup for Tauri v2 (webkit2gtk-4.1 + libsoup-3.0).
# Extracts Ubuntu -dev packages into ~/.local/devsys/root without sudo and exports PKG_CONFIG_PATH / LIBRARY_PATH.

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
  done
)

if [ ! -e "$ROOT/usr/lib/x86_64-linux-gnu/pkgconfig/sqlite3.pc" ]; then
  setup_devsys
fi

export PKG_CONFIG_PATH="$ROOT/usr/lib/x86_64-linux-gnu/pkgconfig:$ROOT/usr/share/pkgconfig:${PKG_CONFIG_PATH:-}"
export LIBRARY_PATH="$ROOT/usr/lib/x86_64-linux-gnu:${LIBRARY_PATH:-}"
export CPATH="$ROOT/usr/include:${CPATH:-}"
