#!/usr/bin/env bash
set -euo pipefail
project="$(cd -- "$(dirname -- "$0")/.." && pwd)"
out="${1:?Supply the generated jniLibs output directory}"
if [[ "$(uname -s)" != Linux || "$(uname -m)" != x86_64 ]]; then
  echo 'The staged Android native build script supports Linux x86_64 hosts only.' >&2
  exit 1
fi
sdk="${ANDROID_SDK_ROOT:-${ANDROID_HOME:-}}"
ndk="${ANDROID_NDK_HOME:-${sdk:+$sdk/ndk/27.0.12077973}}"
if [[ -z "$ndk" || ! -f "$ndk/source.properties" ]] || ! grep -Eq '^Pkg.Revision[[:space:]]*=[[:space:]]*27\.0\.12077973[[:space:]]*$' "$ndk/source.properties"; then
  echo 'Install Android NDK 27.0.12077973 through the official SDK manager; set ANDROID_SDK_ROOT or ANDROID_NDK_HOME.' >&2
  exit 1
fi
bin="$ndk/toolchains/llvm/prebuilt/linux-x86_64/bin"
for clang in aarch64-linux-android30-clang x86_64-linux-android30-clang; do
  [[ -x "$bin/$clang" ]] || { echo 'Required NDK linker is missing.' >&2; exit 1; }
done
command -v cargo >/dev/null || { echo 'Pinned Rust toolchain/cargo is required for source builds.' >&2; exit 1; }
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android30-clang"
export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$bin/x86_64-linux-android30-clang"
for pair in 'aarch64-linux-android:arm64-v8a' 'x86_64-linux-android:x86_64'; do
  target="${pair%%:*}"
  abi="${pair##*:}"
  cargo build --manifest-path "$project/native/Cargo.toml" --locked --release --target "$target" --target-dir "$project/native/target"
  mkdir -p "$out/$abi"
  install -m 0644 "$project/native/target/$target/release/liblap_android_jni.so" "$out/$abi/liblap_android_jni.so"
done
