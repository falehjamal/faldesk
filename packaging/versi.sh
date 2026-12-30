#!/bin/bash
# Membuat versi.json, yang dibaca aplikasi untuk mengetahui ada versi baru:
#   bash packaging/versi.sh 0.2.0 FalDesk.exe FalDesk.dmg FalDesk.apk >versi.json
set -euo pipefail
version=$1; shift
files=
for f in "$@"; do
	files+="${files:+,}\"$(basename "$f")\":{\"size\":$(wc -c <"$f" | tr -d ' '),\"sha256\":\"$(sha256sum "$f" | cut -c1-64)\"}"
done
printf '{"version":"%s","files":{%s}}\n' "$version" "$files"
