#!/usr/bin/env bash
set -euo pipefail

# Leave third-party crates at O3 / 16 units so all presets can reuse them.
case "$PRESET" in
  development) opt=1 units=256 incremental=1 ;;
  nightly)    opt=3 units=128 incremental=1 ;;
  fast)       opt=2 units=128 incremental=1 ;;
  production) opt=3 units=16  incremental=0 ;;
  *) exit 2 ;;
esac
export CARGO_INCREMENTAL=$incremental
jobs=$(nproc)
if (( jobs > 6 )); then jobs=6; fi
args=(--release --locked --timings -p pumpkin -j "$jobs")
for crate in pumpkin pumpkin-core pumpkin-data pumpkin-protocol pumpkin-world pumpkin-wasm-host pumpkin-plugin-host; do
  args+=(--config "profile.release.package.$crate.codegen-units=$units"
         --config "profile.release.package.$crate.opt-level=$opt")
done

mkdir -p dist/timings
echo "### $PRESET: O$opt, $units codegen units, incremental=$incremental, jobs=$jobs" >> "$GITHUB_STEP_SUMMARY"
build() {
  local start=$SECONDS
  cargo build "${args[@]}"
  echo "- $1: $((SECONDS - start)) seconds" | tee -a "$GITHUB_STEP_SUMMARY"
  cp "${CARGO_TARGET_DIR:-target}/cargo-timings/cargo-timing.html" "dist/timings/$1.html"
}

build release
if [[ $BENCHMARK == true ]]; then
  build unchanged
  # Only in non-publishing runs. Change a real string in the command registry.
  file=crates/pumpkin-core/src/command/commands/pumpkin.rs
  trap 'git restore -- "$file"' EXIT
  sed -i 's/Display information about WaterMelon\./Show information about WaterMelon./' "$file"
  if git diff --quiet -- "$file"; then exit 1; fi
  build core-edit
  git restore -- "$file"
  trap - EXIT
  build core-restore
fi
