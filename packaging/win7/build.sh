#!/bin/bash
# Membuat FalDesk-Win7.exe untuk Windows 7 SP1, 8, dan 8.1 (64-bit). Jalankan di Git Bash:
#   bash packaging/win7/build.sh
#
# Pustaka standar Rust yang biasa butuh Windows 10. Target `win7` masih mendukung yang
# lama, tapi pustakanya tidak dibagikan jadi, maka ikut dikompilasi di sini. Itu belum
# dianggap stabil oleh Rust, dan `RUSTC_BOOTSTRAP` mengizinkannya tanpa toolchain nightly.
set -euo pipefail
cd "$(dirname "$0")/../.."
command -v nasm >/dev/null || { echo "nasm tidak ada; tanpa itu videonya berkali lipat lebih berat" >&2; exit 1; }
target=x86_64-win7-windows-msvc
rustup component add rust-src
RUSTC_BOOTSTRAP=1 cargo build --release -p faldesk --bin FalDesk --features win7 -Zbuild-std=std,panic_unwind --target "$target"
mkdir -p target/win7
cp "target/$target/release/FalDesk.exe" target/win7/FalDesk-Win7.exe
python packaging/win7/impor.py target/win7/FalDesk-Win7.exe
echo "Selesai: target/win7/FalDesk-Win7.exe"
