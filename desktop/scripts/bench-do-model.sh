#!/usr/bin/env bash
# Asks Apple's small model and "Gemma 4 E2B Skyfall" the same 27 questions
# ("which control was meant?") and prints right answers and times. Nothing is
# pressed, and nothing leaves this Mac.
#
#   pnpm bench:do-model              needs the model from Settings, Do
#   pnpm bench:do-model --download   downloads it first (3.2 GB)
#
# Needs Apple silicon, macOS 27 or later and 16 GB of memory. The first start
# of the model takes about half a minute.
set -euo pipefail

if [ "$(uname -sm)" != "Darwin arm64" ]; then
  echo "This needs a Mac with Apple silicon." >&2
  exit 1
fi
if [ "${1:-}" = "--download" ]; then
  export CLIPY_DO_MODEL_DOWNLOAD=1
fi
HERE="$(cd "$(dirname "$0")" && pwd)"
# In this order: the first one can empty the folder that the second fills.
node "$HERE/setup-native-deps.mjs"
node "$HERE/stage-do-model.mjs" --force
exec bash "$HERE/test-rust.sh" --lib both_small_models_side_by_side -- --ignored --nocapture
