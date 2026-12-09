#!/bin/bash
# Build tune-bridge for ARMv6 (arm-unknown-linux-gnueabihf: Pi Zero, Zero W,
# Pi 1) with cargo-zigbuild.
#
# Why not cross, as for the other Linux ARM targets: cross refuses armhf
# packages for this target (Debian/Ubuntu armhf is ARMv7), so the ALSA
# headers cannot come from apt. ALSA is only needed at link time (the board
# loads its own libasound), so its armhf packages are unpacked into a
# private sysroot, and zig links against glibc 2.31 so the binary runs on
# Raspberry Pi OS Bullseye and later.
set -euo pipefail

TARGET=arm-unknown-linux-gnueabihf
GLIBC=2.31
ZIG_VERSION=0.13.0
WORK="${RUNNER_TEMP:-/tmp}/armv6-build"
SYSROOT="$WORK/sysroot"
DEBIAN=https://deb.debian.org/debian

mkdir -p "$WORK" "$SYSROOT"

# zig
curl -fsSL --retry 3 "https://ziglang.org/download/$ZIG_VERSION/zig-linux-x86_64-$ZIG_VERSION.tar.xz" \
    | tar -xJ -C "$WORK"
export PATH="$WORK/zig-linux-x86_64-$ZIG_VERSION:$PATH"
command -v cargo-zigbuild >/dev/null || cargo install cargo-zigbuild --locked

# armhf ALSA (libasound2 + libasound2-dev), current Debian stable versions
curl -fsSL --retry 3 "$DEBIAN/dists/bookworm/main/binary-armhf/Packages.xz" | xz -dc > "$WORK/Packages"
for pkg in libasound2 libasound2-dev; do
    file=$(awk -v want="Package: $pkg" '$0 == want {p = 1} p && /^Filename:/ {print $2; exit}' "$WORK/Packages")
    [ -n "$file" ] || { echo "armhf package $pkg not found" >&2; exit 1; }
    curl -fsSL --retry 3 -o "$WORK/$pkg.deb" "$DEBIAN/$file"
    dpkg-deb -x "$WORK/$pkg.deb" "$SYSROOT"
done

export PKG_CONFIG_ALLOW_CROSS=1
export PKG_CONFIG_SYSROOT_DIR="$SYSROOT"
export PKG_CONFIG_LIBDIR="$SYSROOT/usr/lib/arm-linux-gnueabihf/pkgconfig"

# Output lands in target/$TARGET/release, like the other targets.
cargo zigbuild --release -p oaat-cli --target "$TARGET.$GLIBC"
