---
title: Cross-compilation
---

On Linux, pass a Rust target triple with `--target`. For a standard Rust binary with a Cargo.toml, run these commands in the project directory.

```sh
# Install the target standard library in the project's Rust toolchain
rustup target add aarch64-unknown-linux-gnu
# With a configured Cargo cross-linker
anvix build --target aarch64-unknown-linux-gnu
# Use installed Zig and cargo-zigbuild for linking
anvix build --target aarch64-unknown-linux-gnu --zig
# Reuse the daemon and consume a single Cargo target's native output
anvix build --debug --cargo-native --target aarch64-unknown-linux-gnu --zig :app
```

`--target=TRIPLE` also works. The platform appears in plans, traces and C/C++ compile_commands.json. Watch mode retains the selection. Omitting the flag preserves rule defaults. With `--target`, `run` and `test` refuse execution. Use a target device or emulator. Migrate lowercase build.ts projects to BUILD.ts or Cargo discovery.

| Rule  | Behavior                                                                                                                                                                                                                                                          |
| ----- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Cargo | Passes `--target` to Cargo and rejects conflicting rule targets. `--zig` uses cargo-zigbuild and still locates artifacts via Cargo JSON.                                                                                                                          |
| C/C++ | Uses Clang `--target` for preprocessing and compilation, ar for archives and LLD for linking. Supply target headers and libraries via a sysroot in `flags` and `linkFlags`. `--zig` switches to zig cc, zig c++ and zig ar. Shared libraries follow Linux naming. |
| Lisette | Maps the triple to `lis build --target GOOS/GOARCH` using the Go mapping below. Disables CGO and rejects conflicting rule targets. |
| Go    | `goBinary` and discovered projects set GOOS, GOARCH and CGO_ENABLED=0 from the triple. Only pure Go cross-builds work.                                                                                                                                            |
| Zig   | `zigBinary` passes `-target` and build.zig projects receive `-Dtarget`. For example, aarch64-unknown-linux-gnu maps to aarch64-linux-gnu.                                                                                                                         |

In BUILD.ts, `__host` identifies the machine running Anvix. `__target` has type `string | undefined`. Here the generator builds and runs on the host, then its generated C source compiles for the target.

```ts
const generator = ccBinary({ name: "generator", srcs: ["generator.c"] });
const generated = genRule({
  name: "source",
  tool: generator,
  args: ["{out}", __target ?? __host.arch],
  out: "generated.c",
});
ccLibrary({ name: "core", srcs: [], deps: [generated] });
```

```sh
anvix build --target aarch64-unknown-linux-gnu --zig :core
anvix compdb --target aarch64-unknown-linux-gnu --zig :core
```

Anvix reanalyzes a `tool` Artifact and its dependencies for the host, marking them `[host]` in the plan. Ordinary `deps` retain the target configuration. External `genRule` commands run on the host. SDK scripts must choose their own toolchains and libraries. Use `{target}` in `args` or `env` for the original triple in cross-builds. Custom `toolBuild` rules must use it explicitly. uv wheel and sync lack cross-platform support. Declare Rust standard libraries in [rustup()](/en/toolchains/) via `targets`. Selecting a target alone does not install cross-compilers or SDKs.

## Cross-compile the Anvix CLI from Linux

In the Anvix repository root, install target standard libraries for the pinned nightly. This example uses Zig 0.17.1, cargo-zigbuild 0.24.1 and GNU tar.

```sh
rustup target add x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu
./anvix build --target x86_64-pc-windows-gnu --zig //release:archive
./anvix build --target aarch64-apple-darwin --zig //release:archive
./anvix build --target x86_64-apple-darwin --zig //release:archive
./anvix build --target aarch64-unknown-linux-gnu --zig //release:archive
```

Use `:anvix` for just the executable. For `//release:archive`, Anvix builds a host packaging tool that runs `bundle --binary` to copy the target executable and license. The last line prints the cache path to `anvix-<triple>.tar.gz`. Releases build native Linux x86_64 and all four cross-builds on one Ubuntu runner.

macOS and Windows support is experimental. Both run in the foreground by default and reject explicit Linux daemon requests. Windows manages services with Job Objects and rehashes files to verify caches. Linux retains inotify, reflink and daemon optimizations.

For Linux-to-macOS builds, the root `BUILD.ts` uses target-specific Rust linker flags to load text stubs from `crates/anvix-platform/darwin/`. They declare CoreFoundation, CoreServices and Security symbols for tsrs file watching and TLS verification. macOS provides the implementations at runtime. Review imports after tsrs or TLS upgrades. Other Apple framework consumers may need a full SDK.
