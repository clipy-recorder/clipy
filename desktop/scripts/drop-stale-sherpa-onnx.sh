#!/usr/bin/env bash
# rust-cache restores target/sherpa-onnx-prebuilt only in part: the extracted
# lib folder can come back without its static libraries. sherpa-onnx-sys's
# build script reuses any lib folder that exists without looking inside, so
# when its rlib has to be rebuilt the link fails with "could not find native
# static library `sherpa-onnx-c-api`". Start that crate over (its build script
# extracts SHERPA_ONNX_ARCHIVE_DIR's archive again) unless the libraries are
# there.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/../src-tauri"

prebuilt=target/sherpa-onnx-prebuilt
stale=""
for lib in "$prebuilt"/*/lib; do
  [ -d "$lib" ] || continue
  [ -f "$lib/libsherpa-onnx-c-api.a" ] || stale+="$lib has no libsherpa-onnx-c-api.a; "
done

# Build-script outputs of host builds (target/<profile>/build) and --target
# builds (target/<triple>/<profile>/build). sherpa-onnx-sys 2.0.2 prints one
# `cargo:rustc-link-search=native=<lib dir>` line.
outputs=()
while IFS= read -r out; do
  outputs+=("$out")
  dir=$(awk 'sub(/^cargo:rustc-link-search=(native=)?/, "") { print; exit }' "$out")
  if [ -n "$dir" ] && [ ! -f "$dir/libsherpa-onnx-c-api.a" ]; then
    stale+="$out links from $dir, which has no libsherpa-onnx-c-api.a; "
  fi
done < <(find target -path '*/build/sherpa-onnx-sys-*/output' -type f 2>/dev/null)

if [ -z "$stale" ]; then
  echo "sherpa-onnx build output is complete or absent"
  exit 0
fi

echo "Rebuilding sherpa-onnx-sys: $stale"
# The prebuilt folder is shared by every profile, so every profile that built
# sherpa-onnx-sys must rerun its build script: remove the crate's build output,
# fingerprints and compiled library from each one (what `cargo clean -p` does
# for a single profile).
rm -rf "$prebuilt"
if [ "${#outputs[@]}" -gt 0 ]; then
  for out in "${outputs[@]}"; do
    profile=$(dirname "$(dirname "$(dirname "$out")")")
    rm -rf "$profile"/build/sherpa-onnx-sys-* \
      "$profile"/.fingerprint/sherpa-onnx-sys-* \
      "$profile"/deps/libsherpa_onnx_sys-* \
      "$profile"/deps/sherpa_onnx_sys-*
  done
fi
