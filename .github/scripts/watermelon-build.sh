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
    world_transfer tab_list_cleanup_keeps_a_reconnected_players_entry \
    chunk_becomes_ready legacy_center_chunk center_chunk_deferred direct_chunk_edit

  # Link the probe against the integration host's exact core artifact. The
  # persistent cache can contain other revisions and dependency feature sets.
  native_test=("${args[@]}" -p pumpkin-core --test native_player_list)
  core=$(cargo test "${native_test[@]}" --no-run --message-format=json-render-diagnostics |
    python3 -c 'import json, sys
artifacts = (json.loads(line) for line in sys.stdin)
[core] = [path for a in artifacts if a["reason"] == "compiler-artifact"
          and a["target"]["name"] == "pumpkin_core"
          for path in a["filenames"] if path.endswith(".rlib")]
print(core)')
  deps="${CARGO_TARGET_DIR:-target}/release/deps"
  probe="$(realpath "$deps")/libplayer_list_probe.so"
  read -r -a flags <<< "$RUSTFLAGS"
  rustc "${flags[@]}" --edition=2024 --crate-type=cdylib -C opt-level="$opt" \
    -C codegen-units="$units" --extern "pumpkin_core=$core" -L "dependency=$deps" \
    crates/pumpkin-core/tests/fixture/player_list_probe.rs -o "$probe"
  PUMPKIN_PLAYER_LIST_PROBE="$probe" cargo test "${native_test[@]}" -- --include-ignored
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
