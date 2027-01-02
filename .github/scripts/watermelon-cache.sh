#!/usr/bin/env bash
set -euo pipefail

# Keep the checkout disposable. Only this runner's trusted master builds share state.
root="$HOME/.cache/watermelon/$GITHUB_REPOSITORY_ID/$RUNNER_NAME"
[[ $GITHUB_REF == refs/heads/master ]]
target="$root/target"
pack="$root/datapack-$(git rev-parse HEAD:crates/pumpkin-data/build.rs)-$(git rev-parse HEAD:assets/conventional_tags)"

case "$1" in
  prepare)
    mkdir -p "$root"
    # A compiler change invalidates every crate. Bound old dependency variants too.
    compiler=$(rustc -V)
    if [[ -d $target ]]; then
      if [[ $(cat "$root/compiler" 2>/dev/null || true) != "$compiler" ]]; then
        rm -rf -- "$target"
      elif (( $(du -sm "$target" | cut -f1) > 32768 )); then
        rm -rf -- "$target/release/incremental"
        if (( $(du -sm "$target" | cut -f1) > 32768 )); then rm -rf -- "$target"; fi
      fi
    fi
    echo "$compiler" > "$root/compiler"
    echo "CARGO_TARGET_DIR=$target" >> "$GITHUB_ENV"
    rm -rf -- "$target/cargo-timings" "$root/datapack.tmp"
    for old in "$root"/datapack-*; do
      if [[ $old != "$pack" ]]; then rm -rf -- "$old"; fi
    done
    # Preserve mtimes: thousands of include_str! calls depend on these inputs.
    if [[ -d $pack ]]; then
      cp -a "$pack" assets/datapack
      echo 'Restored Minecraft datapack'
    elif [[ -d $target ]]; then
      # The generated files live outside OUT_DIR. Force build.rs to recreate them.
      cargo clean --release --target-dir "$target" -p pumpkin-data
    fi
    ;;
  save)
    if [[ ! -d $pack ]]; then
      test -d assets/datapack/data/minecraft
      cp -a assets/datapack "$root/datapack.tmp"
      mv "$root/datapack.tmp" "$pack"
    fi
    du -sh "$target" "$pack"
    ;;
  *) exit 2 ;;
esac
