#!/usr/bin/env bash
set -euo pipefail

# The initial build includes any work caused by a change to the pinned host.
# Keep one timings report for each invocation, including a separate WASI build.
out="$RUNNER_TEMP/plugin-timings/${TARGET_NAME:-linux}"
mkdir -p "$out"
build() {
  local label=$1 start=$SECONDS
  shift
  cargo build --release --locked --timings --lib "$@"
  echo "- ${TARGET_NAME:-linux} $label: $((SECONDS - start)) seconds" | tee -a "$GITHUB_STEP_SUMMARY"
  cp "$CARGO_TARGET_DIR/cargo-timings/cargo-timing.html" "$out/$label.html"
}

build initial "$@"
if [[ ${BENCHMARK:-false} == true ]]; then
  build unchanged "$@"
  git diff --exit-code -- src/lib.rs
  trap 'git restore -- src/lib.rs' EXIT
  # Force a real change to the cdylib without depending on plugin-specific code.
  printf '\n#[used]\nstatic WATERMELON_TIMING_PROBE: [u8; 4] = *b"time";\n' >> src/lib.rs
  build plugin-edit "$@"
  git restore -- src/lib.rs
  trap - EXIT
  build restored "$@"
fi
echo "$WATERMELON_REVISION" > "${CARGO_TARGET_DIR%/target}/last-host"
