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
for out in target/*/build/sherpa-onnx-sys-*/output; do
  [ -f "$out" ] || continue
  dir=$(sed -n 's/^cargo:rustc-link-search=\(native=\)\{0,1\}//p' "$out" | head -1)
  if [ -n "$dir" ] && [ ! -f "$dir/libsherpa-onnx-c-api.a" ]; then
    stale="$out links from $dir, which has no libsherpa-onnx-c-api.a"
  fi
done
if [ -n "$stale" ]; then
  echo "Rebuilding sherpa-onnx-sys: $stale"
  rm -rf "$prebuilt"
  cargo clean --locked -p sherpa-onnx-sys
else
  echo "sherpa-onnx build output is complete or absent"
fi
