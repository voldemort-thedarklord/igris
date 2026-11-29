#!/usr/bin/env bash
# Rootless Windows x64 cross-compilation & NSIS installer build from Linux via cargo-xwin.
# Never modifies host system packages and never exports Linux PKG_CONFIG_PATH/CPATH into MSVC builds.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"
cd "$REPO_ROOT"

DEVSYS="$HOME/.local/devsys"
LINUX_LIBDIR="$DEVSYS/root/usr/lib/x86_64-linux-gnu"
WIN_TOOLS="$DEVSYS/win-tools"
OPENSSL_WIN="$DEVSYS/openssl-win64"

OPENSSL_MSI_URL="https://slproweb.com/download/Win64OpenSSL-3_0_22.msi"
OPENSSL_MSI_SHA256="17002549cddbcdd8ffae3359d94a9bf9fb6c8854cd928c9f7e27dfccb4cd3b3b"

# 1. Ensure libclang.so exists for whisper-rs-sys bindgen without polluting env with Linux paths.
if [ ! -e "$LINUX_LIBDIR/libclang.so" ]; then
  bash -c "source '$SCRIPT_DIR/linux-dev-env.sh'"
fi

# 2. Rootlessly install innoextract, nsis-common, scons, and appindicator shim into ~/.local/devsys/win-tools if needed.
APPIND_PC="$WIN_TOOLS/usr/lib/x86_64-linux-gnu/pkgconfig/ayatana-appindicator3-0.1.pc"
if [ ! -x "$WIN_TOOLS/usr/bin/innoextract" ] || [ ! -x "$WIN_TOOLS/usr/bin/scons" ] || [ ! -d "$WIN_TOOLS/usr/share/nsis/Stubs" ] || [ ! -f "$APPIND_PC" ]; then
  echo "==> Installing rootless Windows build helper tools into $WIN_TOOLS..."
  DEB_TMP="$(mktemp -d "$DEVSYS/wintools-debs.XXXXXX")"
  trap 'rm -rf "$DEB_TMP"' EXIT
  mkdir -p "$WIN_TOOLS"
  (
    cd "$DEB_TMP"
    apt-get download \
      innoextract libboost-filesystem1.90.0 libboost-iostreams1.90.0 libboost-program-options1.90.0 \
      nsis-common scons libayatana-appindicator3-dev
    for deb in *.deb; do
      dpkg-deb -x "$deb" "$WIN_TOOLS"
    done
  )
  sed -i "s|^prefix=/usr|prefix=$WIN_TOOLS/usr|g" "$APPIND_PC"
  sed -i '/^Requires:/d' "$APPIND_PC"
  rm -rf "$DEB_TMP"
  trap - EXIT
fi

# 2b. Ensure makensis is relocatable (honors NSISDIR instead of hardcoded /usr/share/nsis).
NEEDS_MAKENSIS=0
if [ ! -x "$WIN_TOOLS/usr/bin/makensis" ]; then
  NEEDS_MAKENSIS=1
elif NSISDIR="$WIN_TOOLS/usr/share/nsis" "$WIN_TOOLS/usr/bin/makensis" -HDRINFO 2>&1 | grep -q 'NSIS_CONFIG_CONST_DATA_PATH'; then
  NEEDS_MAKENSIS=1
fi

if [ "$NEEDS_MAKENSIS" -eq 1 ]; then
  NSIS_TMP="$(mktemp -d "$DEVSYS/nsis-src.XXXXXX")"
  trap 'rm -rf "$NSIS_TMP"' EXIT
  echo "==> Building relocatable makensis from NSIS 3.10 source..."
  curl -fSL "https://sourceforge.net/projects/nsis/files/NSIS%203/3.10/nsis-3.10-src.tar.bz2/download" -o "$NSIS_TMP/nsis-3.10-src.tar.bz2"
  tar -xjf "$NSIS_TMP/nsis-3.10-src.tar.bz2" -C "$NSIS_TMP"
  rm -f "$NSIS_TMP/nsis-3.10-src.tar.bz2"
  NSIS_SRC_DIR="$(find "$NSIS_TMP" -maxdepth 1 -type d -name 'nsis-*-src' | head -n 1)"
  (
    cd "$NSIS_SRC_DIR"
    PYTHONPATH="$WIN_TOOLS/usr/lib/python3/dist-packages${PYTHONPATH:+:$PYTHONPATH}" \
      python3 "$WIN_TOOLS/usr/bin/scons" -j"$(nproc)" \
      SKIPSTUBS=all SKIPPLUGINS=all SKIPUTILS=all SKIPMISC=all \
      NSIS_CONFIG_CONST_DATA_PATH=no \
      PREFIX_DATA="$WIN_TOOLS/usr/share/nsis" \
      PREFIX_CONF="$WIN_TOOLS/etc" \
      APPEND_CXXFLAGS="-Wno-error" \
      makensis
  )
  BUILT_MAKENSIS="$(find "$NSIS_SRC_DIR/build" -type f -name makensis -perm -u+x | head -n 1 || true)"
  if [ -z "$BUILT_MAKENSIS" ]; then
    echo "ERROR: Relocatable makensis binary not found after scons build." >&2
    exit 1
  fi
  mkdir -p "$WIN_TOOLS/usr/bin"
  cp "$BUILT_MAKENSIS" "$WIN_TOOLS/usr/bin/makensis"
  chmod +x "$WIN_TOOLS/usr/bin/makensis"
  if NSISDIR="$WIN_TOOLS/usr/share/nsis" "$WIN_TOOLS/usr/bin/makensis" -HDRINFO 2>&1 | grep -q 'NSIS_CONFIG_CONST_DATA_PATH'; then
    echo "ERROR: Built makensis still has NSIS_CONFIG_CONST_DATA_PATH enabled." >&2
    exit 1
  fi
  echo "==> Relocatable makensis installed to $WIN_TOOLS/usr/bin/makensis"
  rm -rf "$NSIS_TMP"
  trap - EXIT
fi

# 2c. Expose NSIS data subdirectories relative to $WIN_TOOLS/usr so relocatable makensis finds Stubs/Include/Plugins.
for nsis_sub in Bin Contrib Include Plugins Stubs; do
  if [ -d "$WIN_TOOLS/usr/share/nsis/$nsis_sub" ] && [ ! -e "$WIN_TOOLS/usr/$nsis_sub" ]; then
    ln -s "share/nsis/$nsis_sub" "$WIN_TOOLS/usr/$nsis_sub"
  fi
done

# 3. Extract verified OpenSSL 3.0.22 Win64 static /MD libs + headers if not already cached.
if [ ! -f "$OPENSSL_WIN/lib/libcrypto.lib" ] || [ ! -f "$OPENSSL_WIN/lib/libssl.lib" ] || [ ! -f "$OPENSSL_WIN/include/openssl/ssl.h" ]; then
  FREE_KB="$(df -Pk "$DEVSYS" | awk 'NR==2 {print $4}')"
  if [ "${FREE_KB:-0}" -lt 800000 ]; then
    echo "ERROR: Need at least ~800 MB free space to stage and extract OpenSSL MSI cleanly." >&2
    exit 1
  fi

  OSSL_TMP="$(mktemp -d "$DEVSYS/openssl-stage.XXXXXX")"
  cleanup_ossl() {
    rm -rf "$OSSL_TMP"
  }
  trap cleanup_ossl EXIT

  MSI_PATH="$OSSL_TMP/Win64OpenSSL-3_0_22.msi"
  INNER_DIR="$OSSL_TMP/inner"
  EXTRACT_DIR="$OSSL_TMP/extracted"
  mkdir -p "$INNER_DIR" "$EXTRACT_DIR"

  echo "==> Downloading Win64OpenSSL-3_0_22.msi..."
  curl -fL --progress-bar "$OPENSSL_MSI_URL" -o "$MSI_PATH"

  ACTUAL_SHA256="$(sha256sum "$MSI_PATH" | awk '{print $1}')"
  if [ "$ACTUAL_SHA256" != "$OPENSSL_MSI_SHA256" ]; then
    echo "ERROR: SHA-256 mismatch for Win64OpenSSL-3_0_22.msi!" >&2
    echo "  Expected: $OPENSSL_MSI_SHA256" >&2
    echo "  Actual:   $ACTUAL_SHA256" >&2
    exit 1
  fi
  echo "==> SHA-256 verified ($ACTUAL_SHA256). Extracting MainInstaller & OpenSSL libs..."

  7z x -y -o"$INNER_DIR" "$MSI_PATH" MainInstaller >/dev/null
  rm -f "$MSI_PATH"

  LD_LIBRARY_PATH="$WIN_TOOLS/usr/lib/x86_64-linux-gnu${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    "$WIN_TOOLS/usr/bin/innoextract" -e \
      -I "app/include" \
      -I "app/lib/VC/x64/MD/libcrypto_static.lib" \
      -I "app/lib/VC/x64/MD/libssl_static.lib" \
      -d "$EXTRACT_DIR" \
      "$INNER_DIR/MainInstaller" >/dev/null

  SRC_INCLUDE_DIR="$EXTRACT_DIR/app/include"
  CRYPTO_LIB="$EXTRACT_DIR/app/lib/VC/x64/MD/libcrypto_static.lib"
  SSL_LIB="$EXTRACT_DIR/app/lib/VC/x64/MD/libssl_static.lib"

  if [ ! -f "$SRC_INCLUDE_DIR/openssl/ssl.h" ] || [ ! -f "$CRYPTO_LIB" ] || [ ! -f "$SSL_LIB" ]; then
    echo "ERROR: Missing expected OpenSSL headers or static /MD .lib files after extraction." >&2
    exit 1
  fi

  CRYPTO_SIZE="$(wc -c < "$CRYPTO_LIB")"
  if [ "$CRYPTO_SIZE" -lt 3000000 ]; then
    echo "ERROR: Selected crypto lib ($CRYPTO_LIB, $CRYPTO_SIZE bytes) is too small for static archive." >&2
    exit 1
  fi

  rm -rf "$OPENSSL_WIN"
  mkdir -p "$OPENSSL_WIN/lib"
  cp -r "$SRC_INCLUDE_DIR" "$OPENSSL_WIN/include"
  cp "$CRYPTO_LIB" "$OPENSSL_WIN/lib/libcrypto.lib"
  cp "$SSL_LIB" "$OPENSSL_WIN/lib/libssl.lib"
  echo "==> Cached static OpenSSL Win64 headers & libs in $OPENSSL_WIN (libcrypto.lib=${CRYPTO_SIZE} bytes)"

  rm -rf "$OSSL_TMP"
  trap - EXIT
fi

# 4. Configure clean Windows cross-compilation environment.
export LIBCLANG_PATH="$LINUX_LIBDIR"
export CMAKE_POLICY_VERSION_MINIMUM="3.5"

export X86_64_PC_WINDOWS_MSVC_OPENSSL_NO_VENDOR="1"
export X86_64_PC_WINDOWS_MSVC_OPENSSL_STATIC="1"
export X86_64_PC_WINDOWS_MSVC_OPENSSL_DIR="$OPENSSL_WIN"

export OPENSSL_NO_VENDOR="1"
export OPENSSL_STATIC="1"
export OPENSSL_DIR="$OPENSSL_WIN"

export PATH="$WIN_TOOLS/usr/bin:$HOME/.cargo/bin:$PATH"
export PKG_CONFIG_PATH="$WIN_TOOLS/usr/lib/x86_64-linux-gnu/pkgconfig"
export NSISDIR="$WIN_TOOLS/usr/share/nsis"
export CARGO_PROFILE_RELEASE_DEBUG="0"

echo "==> Building Windows x64 release executable & NSIS installer..."
./node_modules/.bin/tauri build \
  --runner cargo-xwin \
  --target x86_64-pc-windows-msvc \
  --bundles nsis
