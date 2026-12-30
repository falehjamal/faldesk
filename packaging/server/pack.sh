#!/bin/bash
# Mengemas server Linux beserta pemasangnya: bash packaging/server/pack.sh BERKAS_SERVER
# Hasilnya target/faldesk-server.tar.gz.
set -euo pipefail
binary=$(realpath "$1")
cd "$(dirname "$0")/../.."
stage=$(mktemp -d)
to=$stage/faldesk-server
mkdir "$to"
install -m 755 "$binary" packaging/server/install.sh "$to/"
cp -r packaging/server/{nginx.conf,faldesk.service,web} "$to/"
cp crates/app/assets/icon.svg "$to/web/"
mkdir -p target
# Mode ditulis eksplisit, karena Windows tidak menyimpan hak menjalankan.
tar -C "$stage" --owner=0 --group=0 --mode='u=rwX,go=rX' -czf target/faldesk-server.tar.gz faldesk-server
rm -rf "$stage"
echo "target/faldesk-server.tar.gz"
