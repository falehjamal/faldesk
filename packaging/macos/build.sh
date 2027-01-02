#!/bin/bash
# Membuat FalDesk.app dan FalDesk.dmg untuk Mac Apple Silicon dan Intel.
# Jalankan di Mac:  bash packaging/macos/build.sh
#
# Tanpa SIGN_ID, aplikasinya ditandatangani ad-hoc: cukup untuk Mac ini sendiri.
# Untuk dibagikan:
#   SIGN_ID="Developer ID Application: Nama (TEAMID)" NOTARY_PROFILE=nama-profil bash packaging/macos/build.sh
set -euo pipefail
cd "$(dirname "$0")/../.."

export MACOSX_DEPLOYMENT_TARGET=12.3
targets=(aarch64-apple-darwin x86_64-apple-darwin)
rustup target add "${targets[@]}"
for t in "${targets[@]}"; do cargo build --release -p faldesk --bin FalDesk --target "$t"; done

version=$(sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
out=target/macos
app=$out/FalDesk.app
rm -rf "$out"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create -output "$app/Contents/MacOS/FalDesk" target/aarch64-apple-darwin/release/FalDesk target/x86_64-apple-darwin/release/FalDesk
sed "s/__VERSION__/$version/g" packaging/macos/Info.plist >"$app/Contents/Info.plist"
cp packaging/macos/FalDesk.icns "$app/Contents/Resources/FalDesk.icns"

sign() { codesign --force --options runtime ${SIGN_ID:+--timestamp} --sign "${SIGN_ID:--}" "$1"; }
sign "$app"
codesign --verify --strict "$app"

stage=$(mktemp -d)
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
hdiutil create -quiet -volname FalDesk -srcfolder "$stage" -format UDZO "$out/FalDesk.dmg"
rm -rf "$stage"

if [ -n "${NOTARY_PROFILE:-}" ]; then
	sign "$out/FalDesk.dmg"
	xcrun notarytool submit "$out/FalDesk.dmg" --keychain-profile "$NOTARY_PROFILE" ${NOTARY_KEYCHAIN:+--keychain "$NOTARY_KEYCHAIN"} --wait
	xcrun stapler staple "$out/FalDesk.dmg"
	spctl --assess --type open --context context:primary-signature --verbose "$out/FalDesk.dmg"
fi
echo "Selesai: $app dan $out/FalDesk.dmg"
