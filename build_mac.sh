#!/usr/bin/env bash
set -euo pipefail

# Build Universal (Apple Silicon + Intel) macOS .app and .dmg for Image Select
ROOT_DIR="$(cd "$(dirname "$0")" && pwd)"
cd "$ROOT_DIR"

echo "==> Checking prerequisites..."
command -v node >/dev/null 2>&1 || { echo "Error: Node.js not installed"; exit 1; }
command -v cargo >/dev/null 2>&1 || { echo "Error: Rust/Cargo not installed"; exit 1; }
xcode-select -p >/dev/null 2>&1 || { echo "Error: Xcode Command Line Tools missing (run: xcode-select --install)"; exit 1; }

echo "==> Installing frontend dependencies..."
npm ci || npm install

echo "==> Adding macOS Universal Rust targets (Apple Silicon + Intel)..."
rustup target add aarch64-apple-darwin x86_64-apple-darwin

echo "==> Sanitizing embedded build paths..."
export RUSTFLAGS="--remap-path-prefix=${ROOT_DIR}=/app --remap-path-prefix=${HOME}=/home"

echo "==> Building Universal macOS .app and .dmg..."
npm run tauri build -- --target universal-apple-darwin

echo "==> Done! Output bundles:"
ls -lh src-tauri/target/universal-apple-darwin/release/bundle/dmg/ || true
ls -ldh src-tauri/target/universal-apple-darwin/release/bundle/macos/ || true
