#!/bin/bash
# Membuat FalDesk.deb untuk Ubuntu, Debian, Linux Mint, dan turunannya (64-bit).
#   bash packaging/linux/build.sh
#
# Perlu gcc, g++, dan nasm. glibc di komputer pembuatnya menentukan versi tertua yang
# bisa memakainya, jadi yang dirilis dibuat di Ubuntu 22.04 oleh GitHub Actions.
# FalDesk yang sudah jadi juga bisa dikemas:  bash packaging/linux/build.sh letak/FalDesk
set -euo pipefail
cd "$(dirname "$0")/../.."

bin=${1:-}
if [ -z "$bin" ]; then
	command -v nasm >/dev/null || { echo "nasm tidak ada; tanpa itu videonya berkali lipat lebih berat" >&2; exit 1; }
	cargo build --release -p faldesk --bin FalDesk
	bin=target/release/FalDesk
fi
version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
out=target/linux
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
chmod 755 "$root"
install -Dm755 "$bin" "$root/usr/bin/faldesk"
install -Dm644 packaging/linux/faldesk.desktop "$root/usr/share/applications/faldesk.desktop"
install -Dm644 crates/app/assets/icon.svg "$root/usr/share/icons/hicolor/scalable/apps/faldesk.svg"
install -Dm644 LICENSE "$root/usr/share/doc/faldesk/copyright"
mkdir -p "$root/DEBIAN"
sed "s/__VERSION__/$version/; s/__SIZE__/$(du -sk "$root/usr" | cut -f1)/" packaging/linux/control >"$root/DEBIAN/control"
mkdir -p "$out"
dpkg-deb --root-owner-group -Zxz --build "$root" "$out/FalDesk.deb"
echo "Selesai: $out/FalDesk.deb"
