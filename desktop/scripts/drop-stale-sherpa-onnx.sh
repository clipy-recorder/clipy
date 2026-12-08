#!/usr/bin/env bash
# rust-cache restores target/sherpa-onnx-prebuilt only in part: the extracted
# lib folder can come back without its static libraries. sherpa-onnx-sys's
# build script reuses any lib folder that exists without looking inside, so
# when its rlib has to be rebuilt the link fails with "could not find native
# static library `sherpa-onnx-c-api`". Start that crate over (its build script
# extracts SHERPA_ONNX_ARCHIVE_DIR's archive again) unless the libraries are
# there. Run from desktop/src-tauri.
set -euo pipefail

prebuilt=target/sherpa-onnx-prebuilt
stale=""
for lib in "$prebuilt"/*/lib; do
  [ -d "$lib" ] || continue
  [ -f "$lib/libsherpa-onnx-c-api.a" ] || stale="$lib has no libsherpa-onnx-c-api.a"
done
# Host builds (target/<profile>/build) and --target builds
# (target/<triple>/<profile>/build).
while IFS= read -r out; do
  dir=$(awk 'sub(/^cargo:rustc-link-search=(native=)?/, "") { print; exit }' "$out")
  if [ -n "$dir" ] && [ ! -f "$dir/libsherpa-onnx-c-api.a" ]; then
    stale="$out links from $dir, which has no libsherpa-onnx-c-api.a"
  fi
done < <(find target -path '*/build/sherpa-onnx-sys-*/output' -type f 2>/dev/null)
if [ -n "$stale" ]; then
  echo "Rebuilding sherpa-onnx-sys: $stale"
  rm -rf "$prebuilt"
  cargo clean --locked -p sherpa-onnx-sys
else
  echo "sherpa-onnx build output is complete or absent"
fi
