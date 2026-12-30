#!/usr/bin/env bash
# Membuat APK FalDesk. Perlu Android SDK, NDK 28, JDK 17 ke atas, dan
#   rustup target add aarch64-linux-android x86_64-linux-android
# Pemakaian: bash android/build.sh [debug|release] [arm64-v8a] [x86_64]
#   arm64-v8a untuk HP, x86_64 untuk emulator; tanpa pilihan, arm64-v8a.
set -euo pipefail
cd "$(dirname "$0")/.."
kind=${1:-debug}; shift || true
abis=("$@"); [ ${#abis[@]} -gt 0 ] || abis=(arm64-v8a)
case "$kind" in debug) flags=();; release) flags=(--release);; *) echo "Pilih debug atau release"; exit 1;; esac

ndk=$(sed -n 's/.*ndkVersion = "\(.*\)"/\1/p' android/app/build.gradle.kts)
api=$(sed -n 's/.*minSdk = \([0-9]*\).*/\1/p' android/app/build.gradle.kts)
case "$(uname -s)" in
  MINGW*|MSYS*) sdk=$(cygpath -m "${ANDROID_HOME:-$LOCALAPPDATA/Android/Sdk}"); os=windows-x86_64; cmd=.cmd; exe=.exe;;
  Darwin) sdk=${ANDROID_HOME:-$HOME/Library/Android/sdk}; os=darwin-x86_64; cmd=; exe=;;
  *) sdk=${ANDROID_HOME:-$HOME/Android/Sdk}; os=linux-x86_64; cmd=; exe=;;
esac
export ANDROID_HOME=$sdk
# Java bawaan Android Studio pasti cocok; yang di PATH bisa terlalu baru.
[ -n "${JAVA_HOME:-}" ] || [ ! -d "/c/Program Files/Android/Android Studio/jbr" ] || export JAVA_HOME="C:/Program Files/Android/Android Studio/jbr"
bin=$sdk/ndk/$ndk/toolchains/llvm/prebuilt/$os/bin
[ -d "$bin" ] || { echo "NDK $ndk belum terpasang di $sdk"; exit 1; }

# Hanya yang diminta kali ini yang ikut ke APK.
libs=target/android/jniLibs
rm -rf "$libs"
for abi in "${abis[@]}"; do
  case "$abi" in arm64-v8a) t=aarch64-linux-android;; x86_64) t=x86_64-linux-android;; *) echo "ABI $abi tidak dikenal"; exit 1;; esac
  low=${t//-/_}; up=$(tr a-z A-Z <<<"$low")
  export "CC_$low=$bin/$t$api-clang$cmd" "AR_$low=$bin/llvm-ar$exe" "CARGO_TARGET_${up}_LINKER=$bin/$t$api-clang$cmd"
  cargo build ${flags[@]+"${flags[@]}"} -p faldesk-android --target "$t"
  mkdir -p "$libs/$abi"
  cp "target/$t/$kind/libfaldesk_android.so" "$libs/$abi/"
done

(cd android && ./gradlew --console=plain -q "assemble${kind^}")
cp "target/android/app/outputs/apk/$kind/app-$kind.apk" target/android/FalDesk.apk
ls -l target/android/FalDesk.apk
