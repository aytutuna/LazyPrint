#!/bin/bash
# Builds the state machine's Rust library for Windows: lazyprint_state_ffi.dll for each architecture, the C# bindings
# that go with it and the third-party notices. Each architecture gets a folder under <out> that holds all three. Needs
# cargo (with the rustup target of an architecture asked for) and uniffi-bindgen-cs, at the version of uniffi in
# core/Cargo.lock.
#   rust_state_build.sh <out dir> [x64] [arm64]
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$1"
shift
archs=("$@")
[ ${#archs[@]} -eq 0 ] && archs=(x64)

mkdir -p "$out"
out="$(cd "$out" && pwd)"
target="${CARGO_TARGET_DIR:-$root/core/target}"
py="$(command -v python || command -v python3)"

for arch in "${archs[@]}"; do
  case "$arch" in
    x64) triple=x86_64-pc-windows-msvc ;;
    arm64) triple=aarch64-pc-windows-msvc ;;
    *) echo "unknown architecture $arch" >&2; exit 1 ;;
  esac
  # The C runtime is linked in: a Store package does not carry the Visual C++ redistributable, and a clean PC may not have it.
  (cd "$root/core" && CARGO_TARGET_DIR="$target" RUSTFLAGS="-C target-feature=+crt-static" cargo build --release --locked -p lazyprint-state-ffi --target "$triple")
  rm -rf "${out:?}/$arch"
  mkdir -p "$out/$arch"
  cp "$target/$triple/release/lazyprint_state_ffi.dll" "$out/$arch/"
  "$py" -I "$(dirname "$0")/check_pe_imports.py" "$out/$arch/lazyprint_state_ffi.dll"
  # The bindings are the same whichever architecture they were read from.
  (cd "$root/core" && uniffi-bindgen-cs --library "$out/$arch/lazyprint_state_ffi.dll" --out-dir "$out/$arch")
  "$py" -I "$(dirname "$0")/rust_notices.py" "$root/core" "$triple" "$out/$arch/RUST-THIRD-PARTY-NOTICES.txt"
  echo "built $out/$arch"
done
