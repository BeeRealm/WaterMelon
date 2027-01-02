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
args=(--release --locked -j "$jobs")
for crate in pumpkin pumpkin-core pumpkin-data pumpkin-protocol pumpkin-world pumpkin-wasm-host pumpkin-plugin-host; do
  args+=(--config "profile.release.package.$crate.codegen-units=$units"
         --config "profile.release.package.$crate.opt-level=$opt")
done

mkdir -p dist/timings
echo "### $PRESET: O$opt, $units codegen units, incremental=$incremental, jobs=$jobs" >> "$GITHUB_STEP_SUMMARY"
build() {
  local start=$SECONDS
  cargo build "${args[@]}" --timings -p pumpkin
  echo "- $1: $((SECONDS - start)) seconds" | tee -a "$GITHUB_STEP_SUMMARY"
  cp "${CARGO_TARGET_DIR:-target}/cargo-timings/cargo-timing.html" "dist/timings/$1.html"
}

build release
if [[ $BENCHMARK != true ]]; then
  # Use the same release configuration as the host. Limit the number of
  # simultaneous server fixtures, each of which owns a runtime and a world.
  cargo test "${args[@]}" -p pumpkin-util --lib snapshot::
  cargo test "${args[@]}" -p pumpkin-core --lib -- \
    --test-threads=2 shared_cell:: resend_chunk chunk_resend interrupted_join_transfer \
    world_transfer tab_list_cleanup_keeps_a_reconnected_players_entry player_disconnect_releases_tickets \
    world_audience_follows_players_between_overworld_arenas credits_ end_portal_return \
    chunk_becomes_ready legacy_center_chunk center_chunk_deferred direct_chunk_edit

  # Let Cargo resolve the integration host's dev dependencies for the separately
  # linked cdylib, even when the build directory is outside the target directory.
  cargo build "${args[@]}" -p pumpkin-core --example player_list_probe
  probe=$(realpath "${CARGO_TARGET_DIR:-target}/release/examples/libplayer_list_probe.so")
  PUMPKIN_PLAYER_LIST_PROBE="$probe" cargo test "${args[@]}" -p pumpkin-core \
    --test native_player_list -- --include-ignored
fi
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
