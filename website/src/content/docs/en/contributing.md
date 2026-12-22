---
title: Build Anvix from source
---

On Linux x86_64 glibc, install rustup, GCC/G++, binutils, GNU Make and GNU sed. The first run needs network access or cached dependencies.

## Build and test

Run these commands from the repository root.

```sh
./anvix check
./anvix query
./anvix plan :dist
./anvix build :anvix
./anvix run :anvix -- --version
./anvix test
./anvix test :fmt :lint
```

The [root build file](https://github.com/SunDoge/anvix/blob/main/BUILD.tyl) manages this repository. If `target/release/anvix` is missing, the launcher bootstraps the CLI with Cargo. Building Anvix requires no npm. Run `./anvix build :anvix` during development. If SDK or compiler interface changes prevent the old CLI from reading a new build file, force a bootstrap with `ANVIX_BOOTSTRAP=1 ./anvix build :anvix`.

The repository launcher and CI default to Tyle. Use `ANVIX_FRONTEND=ts ./anvix check` to check the TypeScript rules. In `examples/player` and `examples/score`, use `ANVIX_FRONTEND=ts ./anvix run examples/player` or the corresponding score command to exercise the legacy lowercase `build.ts` without a target label.

For the CLI alone, run `./anvix build :anvix`. The full `./anvix build` also packages the runtime, builds documentation and checks benchmark scripts. Install mise first so Anvix can provision Bun as pinned in [WORKSPACE.ts](https://github.com/SunDoge/anvix/blob/main/WORKSPACE.ts). The `rust-toolchain.toml` file lets rustup select the same Rust version during bootstrap.

The launcher and CI prepare a Cargo directory source for Buck2 before compiling
Anvix. The independent bootstrap reads the pinned Git source and package names
from `Cargo.lock`, fetches just the required crate directories through Anvix's
shared partial Git cache, and generates Cargo-compatible manifests and per-file
checksums under `.anvix/cargo-sources/`. Cargo retains the original Git source
and revision in the lockfile. For direct Cargo commands, run
`./tools/cargo-bootstrap/prepare` once first. A clean checkout without a prepared
directory source can still use Cargo's own shallow Git fetch.

## Develop with Tyle

A normal Cargo build fetches Tyle over HTTPS at the commit recorded in `Cargo.lock`. It works without an existing Anvix binary or a local Tyle checkout. To compile Anvix against local Tyle changes, opt into the Cargo patch below. The separate lockfile keeps local paths out of the release lock.

```sh
./anvix repo edit tyle
# Test Tyle independently before testing the embedded compiler.
cargo test --locked --manifest-path repos/tyle/Cargo.toml -p tyle-cli --test lsp
mkdir -p .anvix/tyle-dev
cp Cargo.lock .anvix/tyle-dev/Cargo.lock
cargo run --config .cargo/tyle.toml -- tyle check repos/tyle/examples/gui.tyl
git -C repos/tyle var GIT_AUTHOR_IDENT
git -C repos/tyle var GIT_COMMITTER_IDENT
./anvix repo push tyle --dry-run
```

Seed the development lock once. Edit and commit Tyle files in `repos/tyle`. On a clean branch, preview the SSH push with `--dry-run` and omit the flag to send commits. After merging upstream, switch the checkout back to `main`, run `./anvix repo update tyle`, then run `cargo update -p tyle --precise <commit>` with the same SHA as `anvix.lock`. Review both lockfiles together. The embedded checker accepts a single module. See [Tyle build rules](/en/targets/#build-with-tyle) for the build entry point.

## Core design principles

Use these principles to review public APIs when adding or changing rules and providers.

1. **Explicit.** Users choose tools, dependencies, and build methods. For example, `builder: zigbuild({ glibc: "2.35" })` selects cargo-zigbuild. Passing `glibc` alone must never switch the Cargo backend.
2. **Clear.** Give each provider its own types and options. Reject invalid combinations during TypeScript checking whenever possible. Test that passing GPG’s `armor` to `codesign` fails type checking. Check host tool availability at runtime.
3. **Composable.** Return typed `Artifact` or `Provider` values that users can combine through variables, functions, and modules. For example, store the bundle returned by `sign()` in `signed` and pass it to both ZIP and DMG rules without reconstructing output paths.

See [cross-compilation](/en/cross/) and [application packaging](/en/packaging/).

## Rust workspace

All crates share the workspace version and ship with the CLI.

| Crate              | Responsibility                                                                              |
| ------------------ | ------------------------------------------------------------------------------------------- |
| `anvix`            | CLI, petgraph dependency graph, DICE incremental evaluation and scheduling                  |
| `anvix-package` | Archives, installers, runtime library inspection and relocation |
| `anvix-cache` | Local CAS, SQLite fingerprints, output verification and restoration |
| `anvix-remote` | OpenDAL, HTTP, S3, REAPI and Zstandard transfers |
| `anvix-trace` | Build traces, cache metrics, reports and terminal progress |
| `anvix-typescript` | tsrs type checking and incremental compilation                                              |
| `anvix-runtime`    | Embedded SDK and QuickJS runtime                                             |
| `anvix-platform`   | Path checks, file matching, copying, directory publication, Linux file events and service management |
| `anvix-sources`    | Git ref resolution, shared object cache, patch generation and source export                 |

The CLI selects targets and schedules host tools. `anvix-package` receives a command runner from the CLI. `anvix-cache` validates manifests and asks `anvix-remote` to transfer objects. Both use `anvix-trace` to report measurements. These libraries can be tested without building the CLI or loading QuickJS.

Test all members with `cargo test --workspace --locked` or one library with `cargo test --locked -p anvix-package`.

## Repository targets

Cargo handles Rust crates, macros, `build.rs` and incremental compilation. Anvix lets Cargo check binary freshness before deciding whether to reuse a cached snapshot.

| Target                  | Action                                                                                                                                      |
| ----------------------- | ------------------------------------------------------------------------------------------------------------------------------------------- |
| `:anvix`                | Run cargo build --locked, read Cargo JSON artifact messages and snapshot the binary                                                         |
| `:dist`                 | Generate the standalone CLI, Anvix license and tsrs license and notices. Find the path on the `//:dist` line                                |
| `//release:archive`     | Package `:dist` with the built-in archive rule on Linux, including [cross-built CLIs](/en/cross/)                                                             |
| `:tests`                | Run unit, integration and documentation tests across the Cargo workspace                                                                    |
| `:selfhost`             | Rebuild Anvix using the newly built CLI                                                                                                     |
| `:dist_check`           | Check an example with the packaged CLI in an empty environment without a usable PATH                                                        |
| `:graph_example`        | Build and test the multi-package C++ example with the new CLI                                                                               |
| `:cross`                | Manually verify Linux ARM64 outputs. Requires stable Rust's aarch64-unknown-linux-gnu standard library, cargo-zigbuild, Zig, Go and readelf |
| `:fmt`, `:lint`         | Run rustfmt and Clippy manually. Anvix installs missing components via rustup                                                               |
| `:smoke`, `:smoke_full` | Run manual player regression tests with the new binary. The full suite covers Vulkan and .NET                                               |

## Formatting before push

After installing mise, run this once at the repository root. hk installs a repository-local `pre-push` hook.

```sh
mise install
mise exec -- hk install --mise
```

On push, hk checks Rust and TypeScript files with rustfmt and oxfmt against snapshots of outgoing commits. Uncommitted edits remain intact. Formatting failures block pushes. Run the following before committing and review the fixes.

```sh
mise exec -- hk fix --from-ref origin/main
```

Format a single file with `mise exec -- hk fix BUILD.ts`. For extra checks including Oxlint, use `mise exec -- hk check --from-ref origin/main`. CI runs Clippy. Use `./anvix test :lint` locally. Formatting requires neither Bun nor Node.js.

## Run tests

[CI](https://github.com/SunDoge/anvix/actions/workflows/ci.yml) runs on PRs and pushes to `main`. The `lint` job checks Cargo versions, rustfmt and Clippy alongside the `check` release build. Each job caches dependencies separately. The same candidate CLI checks build scripts, runs tests, builds documentation and benchmarks in `check`.

After pushes to `main`, CI caches the tested CLI by commit SHA, OS and architecture. PRs prefer the baseline commit's CLI. On a miss, CI saves the candidate, cleans workspace crate outputs and builds the baseline reusing valid third-party dependencies. Both run [benchmarks](/en/trace/) sequentially on one runner.

Reproduce the checks from the repository root.

```sh
./anvix check
./anvix test :fmt :lint
./anvix test
./anvix build //website:build //benchmarks:check
```

`./anvix test` runs `:tests`, `:selfhost`, `:dist_check` and `:graph_example` by default. Builds may reuse artifacts, but tests run every time. Request `manual` targets by name.

```sh
./anvix test :smoke
./anvix test :smoke_full
```

Integration tests use temporary directories for incremental invalidation, cache repair, TS diagnostics, C/C++ compilation, Cargo tools and package tests. Both player tests require FFmpeg. The full suite also needs .NET 8 and Vulkan/libplacebo.

## Develop the documentation site

The site uses Astro Starlight. Keep Chinese pages in `website/src/content/docs/` and matching English pages under `en/` with the same filenames. Update both versions together. Localize custom homepage and navigation text in `website/src/ui.ts`. After installing mise, run this from the repository root.

```sh
./anvix run //website:dev
```

The development server supports hot reload. Stop it before checking and building the static site.

```sh
./anvix build //website:check
./anvix build //website:build
```

`website/BUILD.tyl` declares tasks with [bun_project()](/en/workspace/). The build depends on Astro and TypeScript checks and writes to `website/dist/`. Run `./anvix run //website:preview` from the repository root to preview the site and search.
