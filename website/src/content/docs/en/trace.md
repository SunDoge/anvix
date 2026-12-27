---
title: Build performance traces
---

Remote cache Zstd events appear under `compression`. Encoding reports original `bytes` and trial `compressed_bytes`, even when Anvix ultimately uploads raw data. Decoding time includes network waits.

Each build saves Chrome Trace Event JSON in `.anvix/traces/` by default. Run these commands from the project root.

```sh
anvix trace                       # Latest duration, slow tasks and cache statistics
anvix trace list                  # IDs by completion time, newest first
anvix trace show <id>             # Inspect one trace
anvix trace diff                  # Compare the latest two traces
anvix trace diff <old> <new>      # Compare two IDs
anvix trace json > build.json     # Export the latest trace or pass an ID after json
```

Use Open trace file in [Perfetto](https://ui.perfetto.dev/). Each track represents one Anvix worker. Durations include child tasks and workers can overlap. `diff` groups time by category and name, so adding rows overcounts elapsed time. In `traceEvents`, `ts` and `dur` use microseconds. `anvix` records the command, targets, mode, success, total duration and file digest statistics.

- `phase` breaks down workspace lock waits, graph analysis, input checks and execution. `target` timing starts when dependencies are ready. `cargo` distinguishes metadata, output locks and compiler invocations. `fresh` indicates Cargo reused an artifact.
- `graph reuse` indicates reuse of a checked graph. `cargo / metadata reuse`, `cargo / dep-info` and `cc / depfile` show skipped metadata queries, Cargo builds and C/C++ preprocessing respectively. `inputs / batch` distinguishes full hits, partial updates and first scans. External commands report total time without rustc internals.
- `cache` records hits, restores, executions and failures. `verify` indicates daemon revalidation of the previous manifest. Use `snapshot`, `hash` and `io` to isolate snapshot, BLAKE3 and copying costs. Logical file sizes may exceed physical writes with copy-on-write.
- Each build, check, plan, query, compdb, test and watch iteration gets a trace, including errors. Tests include execution. Runs stop timing before program launch. Daemon timing excludes client startup and queuing. Timing excludes trace writes. Killed processes may leave no trace.
- Anvix keeps 100 traces locally through `clean`. Each holds up to 100,000 events, with omissions counted in `anvix.dropped`. Write failures produce warnings. Traces omit full command lines, environment variables and tool output. Review target and file names before sharing. Set `ANVIX_TRACE=0` to disable recording.

## Compare builds

Run both CLIs on the same Linux machine with equal concurrency. Omit the second path to measure only the current version.

```sh
./anvix build :anvix
./anvix run //benchmarks:bench -- "$PWD/target/release/anvix" /path/to/baseline/anvix
```

Anvix type-checks the benchmark script and runs it from `benchmarks/`, so use absolute CLI paths. Temporary projects with 100, 1,000 and 10,000 targets measure cold builds, first warm builds, median time across five unchanged builds, a single leaf edit, restoration of a deleted output and full rebuilds after a shared input changes. File copies sharing upstream dependencies mainly measure scheduling and caching costs.

PR checks build both revisions on one runner and report in the Actions summary. Wall includes CLI startup and communication. Engine measures server time from the trace. Peak is the daemon's peak resident memory so far. Queue sums scheduling waits across tasks and may exceed wall time. Unexpected execution or restore counts, incorrect sampled outputs and incomplete traces fail checks. Timing changes are informational because shared runners vary.

## Compare graph analysis

Use two release builds that support the same Tyle SDK. Run on Linux with Bun and GNU time (`/usr/bin/time`).

```sh
./anvix run //benchmarks:graph -- /path/to/baseline/anvix /path/to/candidate/anvix
```

The benchmark generates 40,000 targets in one package and then across 250 packages. After warmup it alternates the binaries for six runs each and reports median wall time and median peak resident memory. Each `plan //...` includes process startup and plan output. No build actions run. The benchmark verifies the target count and stops if any plan differs byte for byte.

## Tyle incremental type checking

`anvix trace show` reports compile time, function bodies checked and reused, and syntax cache hits in files for each entry point. Inspect `args.tyle_compile` in `anvix trace json` without enabling the VM profiler. Whole-graph reuse skips compilation and produces no compile event.

On Linux, build two release binaries with the same Tyle version and run this command from the repository root. The benchmark generates 40,000 rules with and without a local module and builds only `:r0`. Each round starts a fresh daemon and edits an entry comment five times to force reanalysis without changing the plan. Each JSON line reports times in milliseconds, daemon peak RSS since startup in MiB (`peak`), and VM heap growth in bytes (`heapGrowth`). The first analysis has `i=0`.

```sh
bun benchmarks/tyle.ts /path/to/baseline/anvix /path/to/candidate/anvix
```

## Measure a no-op build

On Linux, keep the working directory, environment and job count stable. Hyperfine 2 injects per-iteration variables that restart the daemon. Remove those two variables when measuring a resident worker. Replace `//:media` with your target. Check for a stable PID in `anvix trace list` and review executions and restores in `anvix trace show`. Cargo projects with custom build scripts may still invoke Cargo to validate inputs even when all actions hit the cache.

```sh
hyperfine --shell=none --warmup 3 --runs 25 \
  'env -u HYPERFINE_ITERATION -u HYPERFINE_RANDOMIZED_ENVIRONMENT_OFFSET anvix build //:media'
```

## Diagnostic logs

Build timing and diagnostics use Rust `tracing`. Performance reports collect only Anvix build spans and remain available with `RUST_LOG=off`. Select modules with `RUST_LOG`. Diagnostics go to stderr, leaving stdout available for scripts. You can debug cache behavior with tracing disabled.

```sh
ANVIX_TRACE=0 RUST_LOG=anvix::cache=trace anvix build
RUST_LOG=anvix::scheduler=debug,anvix::daemon=debug anvix build
```
