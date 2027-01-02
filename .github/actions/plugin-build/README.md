# Incremental plugin builds

Use this action on a trusted plugin's dedicated Linux runner after checking out the plugin and the pinned WaterMelon commit into stable sibling directories. Pin the action itself to a reviewed full commit SHA. The action version and the server revision are independent.

Set `CARGO_TARGET_DIR` to `$HOME/.cache/<plugin>/$GITHUB_REPOSITORY_ID/target` before calling the action. Keep this directory private to the runner. Set the compiler, native flags, six-job limit and release defaults in the calling workflow. Use a clean checkout so Cargo configuration generated for a job is discarded before the next run.

For Git-based plugins, update the WaterMelon checkout `ref`, the manifest's `rev` entries and `Cargo.lock` together. All WaterMelon dependencies, including those from other plugins, must use the same Git revision. The action checks these pins and converts the checkout's locked Git sources to local paths in CI. The repository keeps its ordinary Git dependencies. Plugins already using path dependencies should point at the checked-out WaterMelon tree.

Run `bash "$WATERMELON_BENCHMARK"` from the plugin directory with the same feature and target arguments as the release library. This builds with `--locked --release --lib --timings`. Upload `$RUNNER_TEMP/plugin-timings` and run the usual tests. Use `TARGET_NAME` to distinguish additional targets. The initial timing includes any work caused by a host revision change. Compare it with the previous revision shown in the summary. A first build or a change in compiler, flags or profile may have to populate the cache.

For a manual benchmark, set `BENCHMARK=true` and disable publishing. The script measures an unchanged build, a small change to `src/lib.rs`, and the restored build. The probe adds a retained static to the library. It measures incremental compilation and linking; larger changes can invalidate more code. Tests run on the restored source.

Use `profile: development` for O1 and 256 codegen units on the plugin and local Pumpkin crates. Release keeps O3 with 128 units. External dependencies retain the workflow defaults. Keep development artifacts separate from releases. The WaterMelon release workflow also offers a `development` preset and a benchmark that changes a command description in `pumpkin-core`. Neither mode publishes a GitHub release.
