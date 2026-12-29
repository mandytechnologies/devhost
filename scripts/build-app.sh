#!/bin/sh
# Builds DevHost for both Intel and Apple Silicon Macs (one universal app and .dmg).
# Run from the project folder: ./scripts/build-app.sh
# For a faster build that only runs on this Mac: ./scripts/build-app.sh --here
set -e
cd "$(dirname "$0")/../crates/devhost-app"

if ! command -v cargo >/dev/null 2>&1; then
  echo "Rust is not installed. Run: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
  echo "Then open a new Terminal window and run this script again." >&2
  exit 1
fi

if ! cargo tauri --version >/dev/null 2>&1; then
  echo "Installing the Tauri build tool (one time, takes a few minutes)..."
  cargo install tauri-cli --version '^2' --locked
fi

if [ "$1" = "--here" ]; then
  cargo tauri build
  OUT=../../target/release/bundle
else
  rustup target add aarch64-apple-darwin x86_64-apple-darwin
  cargo tauri build --target universal-apple-darwin
  OUT=../../target/universal-apple-darwin/release/bundle
fi

echo
echo "Done. Your app (runs on Intel and Apple Silicon):"
ls -d "$OUT"/macos/*.app 2>/dev/null || true
ls "$OUT"/dmg/*.dmg 2>/dev/null || true
echo "Copy the .dmg to any Mac, drag DevHost into Applications, then right-click > Open the first time."
