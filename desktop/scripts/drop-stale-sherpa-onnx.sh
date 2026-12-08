#!/usr/bin/env bash
# rust-cache restores target/sherpa-onnx-prebuilt only in part: the extracted
# lib folder can come back without its static libraries. sherpa-onnx-sys's
# build script reuses any lib folder that exists without looking inside, so
# when its rlib has to be rebuilt the link fails with "could not find native
# static library `sherpa-onnx-c-api`". Unless every library is there, start
# that crate over: its build script then extracts the archive in
# SHERPA_ONNX_ARCHIVE_DIR (the Linux jobs stage a verified one) or, where that
# is unset (macOS), downloads the release archive again.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../src-tauri"

target=${CARGO_TARGET_DIR:-target}
prebuilt=$target/sherpa-onnx-prebuilt

# What sherpa-onnx-sys 2.0.2 links with its `static` feature
# (SHERPA_ONNX_STATIC_LIBS in its build.rs).
static_libs=(
  sherpa-onnx-c-api sherpa-onnx-core kaldi-hmm-gmm-core kaldi-native-io-core
  kaldi-decoder-core sherpa-onnx-kaldifst-core sherpa-onnx-fstfar sherpa-onnx-fst
  kaldi-native-fbank-core kissfft-float onnxruntime ssentencepiece_core utf8proc
)

stale=""
# Adds "<where> lacks lib<name>.a" to $stale for each library missing from $1.
check_libs() {
  local dir=$1 where=$2 lib
  for lib in "${static_libs[@]}"; do
    [ -f "$dir/lib$lib.a" ] || stale+="$where lacks lib$lib.a; "
  done
}

for lib in "$prebuilt"/*/lib; do
  [ -d "$lib" ] || continue
  check_libs "$lib" "$lib"
done

# Build-script outputs of host builds (<target>/<profile>/build) and --target
# builds (<target>/<triple>/<profile>/build). sherpa-onnx-sys 2.0.2 prints one
# `cargo:rustc-link-search=native=<lib dir>` line.
while IFS= read -r out; do
  dir=$(awk 'sub(/^cargo:rustc-link-search=(native=)?/, "") { print; exit }' "$out")
  [ -n "$dir" ] && check_libs "$dir" "$out (links from $dir)"
done < <(find "$target" -path '*/build/sherpa-onnx-sys-*/output' -type f 2>/dev/null)

if [ -z "$stale" ]; then
  echo "sherpa-onnx build output is complete or absent"
  exit 0
fi

echo "Rebuilding sherpa-onnx-sys: $stale"
# The prebuilt folder is shared by every profile, so every profile that has
# anything of sherpa-onnx-sys must rerun its build script: remove the crate's
# build output, fingerprints and compiled library from each (what
# `cargo clean -p` does for one profile).
rm -rf "$prebuilt"
while IFS= read -r profile; do
  rm -rf "$profile"/build/sherpa-onnx-sys-* \
    "$profile"/.fingerprint/sherpa-onnx-sys-* \
    "$profile"/deps/libsherpa_onnx_sys-* \
    "$profile"/deps/sherpa_onnx_sys-*
done < <(find "$target" \( -path '*/.fingerprint/sherpa-onnx-sys-*' -o -path '*/build/sherpa-onnx-sys-*' \) \
  -prune -print 2>/dev/null | while IFS= read -r p; do dirname "$(dirname "$p")"; done | sort -u)
