#!/bin/bash
# Memeriksa kode Mac dari Windows (Git Bash): tipe dan API, bukan hasil jadinya.
# Untuk aplikasi yang bisa dijalankan, pakai build.sh di Mac.
set -euo pipefail
cd "$(dirname "$0")/../.."
target=aarch64-apple-darwin
work=target/mac-check
mkdir -p "$work/sdk"
rustup target add "$target"
[ -f "$work/stub-cc.exe" ] || rustc -O packaging/macos/stub-cc.rs -o "$work/stub-cc.exe"
cc="$(cygpath -m "$PWD/$work/stub-cc.exe")"
export CC_aarch64_apple_darwin="$cc" CXX_aarch64_apple_darwin="$cc" AR_aarch64_apple_darwin="$cc"
export SDKROOT="$(cygpath -m "$PWD/$work/sdk")" MACOSX_DEPLOYMENT_TARGET=12.3 CARGO_INCREMENTAL=0
cargo check -p faldesk -p rf-server --tests --target "$target"
