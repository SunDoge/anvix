---
title: Rust and Cargo
---

Without `BUILD.ts` or `build.ts`, Anvix reads the workspace containing `Cargo.toml` directly. No initialization or TypeScript compiler is required. For a workspace with a `server` binary and a `core-utils` library, try these commands at the root.

```sh
anvix query
anvix plan :server
anvix build :core-utils.lib --debug
anvix run :server -- --help
anvix test                  # Default members
anvix test :all             # All members
```

Binaries use `:bin` or `:package.bin` on conflicts. Packages have `:package.test` and libraries also have `:package.lib`. With no root label, build and test honor `default-members` and run uses `default-run` to select a unique program. Find labels with query. Release is the default. Pass `--debug` for dev.

Use [prebuilt SDKs](/en/prebuilt/) with `workspace`, `binary`, `library` or `test` to supply native dependencies to Cargo and its build scripts.

## Run xtask or another Cargo tool

Use `binary` from `anvix/cargo` or `rust.binary` from `anvix/rust`. This example assumes a standalone project with its own lockfile and two subcommands. For a workspace member, point to the workspace manifest and set `package`. Use `bin` to disambiguate binaries.

```ts title="BUILD.ts"
import { binary } from "anvix/cargo";

const xtask = binary({
  name: "xtask",
  manifest: "xtask/Cargo.toml",
  locked: true,
});

xtask.run({
  name: "bindings",
  args: ["bindings"],
});

const schema = xtask.generate({
  name: "schema",
  srcs: ["schema.toml"],
  args: ["schema", "{src:0}", "--output", "{out}"],
  out: "schema.rs",
});
```

```sh
anvix run :bindings
anvix run :xtask -- bindings
anvix build :schema
```

- `run` declares an explicit command for in-place updates. The first two commands above are alternatives. The first runs with the declaring package as its working directory. Pass extra arguments after `--`. Anvix runs the program on every invocation, even when its binary is cached.
- `generate` returns an Artifact you can pass to another rule. The tool must write to `{out}`. Declare all inputs including transitive headers, SDK dependencies and relevant environment variables. Anvix can then reuse the result when the binary and declared inputs are unchanged.
- The binary implements the shared `Executable` interface and is an Artifact accepted by `genRule` and `commandRun`. Set build-time `env` and `deps` on the tool, and runtime ones on the action. When cross-compiling a generated target, Anvix builds its tool for the host. Pass the desired output platform to your generator explicitly if needed.

## Local iteration

```sh
anvix build --debug --cargo-native :serve
anvix run --debug --cargo-native :serve -- --help
anvix build --no-daemon :serve
anvix daemon status
anvix daemon stop
```

The two options work independently. Standard builds keep separate snapshots. Each CLI invocation starts its own client process.

- `--cargo-native` builds one Cargo binary or library, or runs one binary. It uses the path from Cargo JSON directly, skipping top-level hashing, snapshotting and CAS writes. Dependencies still get snapshots. Later builds may overwrite the file and `cargo clean` may delete it. Use default snapshots for distribution, multiple versions or concurrent runs of identically named artifacts.
- On Linux, `build` and `run` reuse a workspace daemon for `BUILD.ts` and discovered projects. Pass `--no-daemon` to bypass it once. `--daemon` remains available. Lowercase `build.ts` uses foreground builds. The client launches the final program. The daemon retains DICE state, handles builds serially and exits after three idle hours by default. Inspect or stop it at the workspace root. A changed environment or CLI binary replaces it.
- The daemon keeps four recent graphs keyed by targets, mode and platform. After taking the workspace lock it drains Linux inotify events and verifies scripts, compiled modules and configuration. Layout changes, lost watches or queue overflow invalidate graphs. Without watches each request repeats analysis. Generator reuse still checks cache manifests. Use foreground mode for tools requiring interactive stdin.

## Cargo metadata and artifacts

The daemon reuses metadata. A native build may skip Cargo when the workspace has no writes and manifests, lockfiles, tool settings, artifacts and inputs listed in `.d` files are unchanged. Default mode still validates and restores snapshots. By default, Cargo checks projects with custom build scripts, external path dependencies, compiler wrappers, rule environments, extra dependencies or cross-compilation. After changing external SDKs, header search paths or implicit inputs, use `--no-daemon` for fresh analysis.

For native binaries with a `build.rs`, opt into `freshness: "depInfo"` only when the script declares all its inputs. In this example, `mediaSdk` is a generated SDK marker. Declare files with `cargo:rerun-if-changed` and environment variables with `cargo:rerun-if-env-changed`.

```ts
import { binary as cargoBinary } from "anvix/cargo";
cargoBinary({
  name: "player",
  package: "plico-player",
  locked: true,
  freshness: "depInfo",
  deps: [mediaSdk],
  env: { PLAYER_LIB_DIR: "{depdir:0}/lib" },
});
```

The Linux daemon fingerprints expanded environment values and dependency paths. It checks the Cargo `.d` file, listed inputs, output and tool configuration. SQLite stores the target, paths and fingerprints without raw environment values. After a restart it also checks workspace file and directory metadata. A scan exceeding 16,384 entries or an unverifiable record disables cross-process reuse. Look for `SQLite dep-info` in `anvix trace json` for hits and miss reasons.

Undeclared system headers, tools or network inputs can cause stale results. Keep the default behavior for such scripts, or set `freshness: "cargo"` to invoke Cargo every time. Cross-compilation, compiler wrappers and out-of-workspace path dependencies still go through Cargo.

Analysis calls `cargo metadata --format-version 1 --no-deps`. The plan indexes `cargoPackages` by package ID, with manifests, targets, features and member path dependencies in `localDependencies`. It preserves aliases, kinds, optional flags and platform conditions, excluding the full third-party graph. `anvix check` validates declarations and metadata. Use `cargo check` for Rust code. Cargo resolves dependencies and handles incremental compilation. Anvix selects artifacts from Cargo JSON by package and target and snapshots them.

Call `cargoWorkspace({locked: true})` in `BUILD.ts` for a strictly typed custom workflow. Alternatively, declare individual targets. Here `server` defines a `tls` feature and an `api` integration test.

```ts
import { binary as cargoBinary, library as cargoLibrary, test as cargoTest } from "anvix/cargo";
cargoLibrary({ name: "core", package: "core-utils" });
cargoBinary({ name: "serve", package: "server", bin: "server", features: ["tls"] });
cargoTest({ name: "api-test", package: "server", test: "api", locked: true });
```

Rules also accept `manifest`, `profile`, `target`, `allFeatures` and `noDefaultFeatures`. An explicit profile takes precedence over CLI settings. Keep Rust dependencies in `Cargo.toml`. Additional `deps` arrive as `ANVIX_DEP_0`, `ANVIX_DEP_1` and so on. For binaries and libraries Anvix also passes `.a`, `.so` and `.o` files to `cargo rustc` as linker arguments.

## Patched external sources

Declare `airhand` in `WORKSPACE.ts` using [Git or HTTP](/en/external/). Reference it in the root `BUILD.ts`.

```ts
import { workspace as cargoWorkspace } from "anvix/cargo";
cargoWorkspace({ locked: true, externalSources: ["airhand"] });
```

Use a stable path in the root `Cargo.toml`. Adjust relative paths for nested manifests.

```toml
[dependencies]
airhand-link = { path = ".anvix/external/by-name/airhand/crates/airhand-link" }
```

`cargoBinary`, `cargoLibrary` and `cargoTest` also accept `externalSources`. Build, run and test prepare selected sources automatically. A changed commit or patch replaces the copy. Build script writes stay in that copy, leaving the snapshot intact. Preserve `.anvix-source` and avoid editing the copy.

Before using rust-analyzer or Cargo directly, run `anvix fetch airhand` to refresh the stable path. `anvix clean` removes copies and snapshots. Cargo must read all member manifests during analysis. Keep external dependencies outside workspace membership with `workspace.exclude` if needed.

## Initialize scripts

At workspace roots, multi-binary packages and libraries, `init` generates `BUILD.ts` and `tsconfig.json`. Single-package, single-binary projects can use lowercase `build.ts` for asset generation.

```sh
cargo new hello
./anvix init hello
./anvix run hello
./anvix run examples/player
./anvix run examples/score
```

`init` reads the sole binary name from metadata and creates `build.ts`, `anvix.d.ts` and `tsconfig.json` without overwriting files. Add `.anvix/` to `.gitignore`. Adapt `build.ts` as follows.

```ts
import { build } from "anvix/legacy";
build({
  bin: "hello",
  cpp: [{ src: "native/lib.cpp", flags: ["-O2"] }],
  assets: {
    DATA: { file: "data.json" },
    GENERATED: {
      tool: "python3",
      inputs: ["generate.py", "data.json"],
      args: ["generate.py", "data.json", "{out}"],
      output: "generated.txt",
    },
  },
});
```

DICE schedules C++ and assets. G++ preprocessing tracks headers. Anvix then passes linker arguments and environment variables through `cargo rustc`. Rust can read generated data with `include_str!(env!("GENERATED"))`. Cargo decides when to recompile Rust. This mode supports init, check, plan, build and run.

- [player](https://github.com/SunDoge/anvix/blob/main/examples/player/build.ts) uses FFmpeg for three grayscale frames, C++ for brightness and tsrs to compile `overlay.ts` for subtitles in QuickJS. Enable libplacebo in `rules/video.ts` with Vulkan and an FFmpeg build supporting the filter.
- [score](https://github.com/SunDoge/anvix/blob/main/examples/score/build.ts) tests a local dot product with a .NET 8 client, Rust TCP server and C++. The client DLL stays in the cache.
