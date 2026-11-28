#!/bin/sh
# Compila keypen para macOS (universal: Apple Silicon + Intel), Linux (x86_64 y
# aarch64, binarios estáticos musl) y Windows (x86_64; en Windows ARM funciona por
# emulación) y, opcionalmente, lo copia al pendrive.
#
# Uso: scripts/build-usb.sh [PUNTO_DE_MONTAJE]
#   p. ej. scripts/build-usb.sh /Volumes/MI_PENDRIVE
#
# Requisitos: rustup (targets aarch64/x86_64-apple-darwin) y Docker para Linux y Windows.
set -eu

cd "$(dirname "$0")/.."
DIST=dist
mkdir -p "$DIST/.keypen/bin"

echo "==> macOS (universal)"
rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null
cargo build --release --target aarch64-apple-darwin
cargo build --release --target x86_64-apple-darwin
lipo -create -output "$DIST/.keypen/bin/keypen-macos" \
  target/aarch64-apple-darwin/release/keypen \
  target/x86_64-apple-darwin/release/keypen

build_linux() { # $1 = plataforma docker, $2 = sufijo
  echo "==> Linux $2 (estático, musl)"
  docker run --rm --platform "$1" \
    -v "$PWD":/src -w /src \
    -v keypen-cargo-registry:/usr/local/cargo/registry \
    rust:1-alpine sh -c "apk add --no-cache musl-dev >/dev/null && cargo build --release --target-dir target/linux-$2"
  cp "target/linux-$2/release/keypen" "$DIST/.keypen/bin/keypen-linux-$2"
}
build_linux linux/arm64 aarch64
build_linux linux/amd64 x86_64

echo "==> Windows x86_64 (mingw)"
docker run --rm \
  -v "$PWD":/src -w /src \
  -v keypen-cargo-registry:/usr/local/cargo/registry \
  rust:1 sh -c "apt-get update -qq >/dev/null && apt-get install -y -qq gcc-mingw-w64-x86-64 >/dev/null \
    && rustup target add x86_64-pc-windows-gnu >/dev/null \
    && cargo build --release --target x86_64-pc-windows-gnu --target-dir target/windows"
cp target/windows/x86_64-pc-windows-gnu/release/keypen.exe "$DIST/.keypen/bin/keypen-windows-x86_64.exe"

cp usb/keypen "$DIST/keypen"
cp usb/keypen.cmd "$DIST/keypen.cmd"
chmod +x "$DIST/keypen" "$DIST"/.keypen/bin/*
echo "==> Binarios en $DIST/"
ls -lh "$DIST/keypen" "$DIST/keypen.cmd" "$DIST"/.keypen/bin/

if [ $# -ge 1 ]; then
  MOUNT=$1
  [ -d "$MOUNT" ] || { echo "no existe $MOUNT" >&2; exit 1; }
  echo "==> Copiando al pendrive $MOUNT (el vault no se toca)"
  mkdir -p "$MOUNT/.keypen/bin"
  cp "$DIST"/.keypen/bin/* "$MOUNT/.keypen/bin/"
  cp "$DIST/keypen" "$MOUNT/keypen"
  cp "$DIST/keypen.cmd" "$MOUNT/keypen.cmd"
  sync
  echo "✅ Listo. Autoriza la nueva versión en cada ordenador donde lo uses:"
  echo "   sh $MOUNT/keypen setup        (macOS, Linux)"
  echo "   E:\\keypen.cmd setup          (Windows; E: = la letra del pendrive)"
fi
