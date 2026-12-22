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

## Linux glibc baseline

### Share a target across C, C++ and Rust

Pass the same provider to each participating rule. The example assumes a Cargo binary that calls a C ABI exported by the native library.

```ts title="BUILD.ts"
import { zig } from "anvix/zig";
import * as cc from "anvix/cc";
import { rust } from "anvix/rust";

const linux = zig.toolchain({
  target: "x86_64-unknown-linux-gnu",
  glibc: "2.28",
});

const native = cc.library({
  name: "native",
  toolchain: linux,
  srcs: ["number.c", "answer.cpp"],
});

const player = rust.binary({
  name: "player",
  toolchain: linux,
  deps: [native],
});
```

Run `anvix build :player`. The provider selects Zig CC/C++ and cargo-zigbuild. Native link inputs use `cargo-zigbuild rustc`. The example was tested with Zig 0.17.1 and cargo-zigbuild 0.24.1. Install both tools and the Rust standard library for the target. Supported triples use `x86_64`, `aarch64`, `i686` or `riscv64gc` with `-unknown-linux-gnu`.

The provider applies to each rule that receives it. It leaves host tools and unrelated dependencies alone. Omit `clang` on C/C++ rules and omit separate `target` and `builder` settings on Rust rules. When linking C++ from Rust, export a C ABI and use compatible C++ runtimes. For shared libraries, declare the libraries to bundle in [app packaging](/en/packaging/).

### Configure an external build

Reuse `linux` from above. Choose the invocation for your project. The files are ordinary Artifacts. The Autotools environment sets `CC`, `CXX`, `AR` and `RANLIB`.

```ts
import { commandRun } from "anvix/core";

const cmake = linux.cmake({ name: "cmake-toolchain" });
const meson = linux.meson({ name: "meson-cross" });

commandRun({
  name: "configure-cmake",
  tool: "cmake",
  args: ["-S", ".", "-B", "build-cmake", "--toolchain", cmake],
});
commandRun({
  name: "configure-meson",
  tool: "meson",
  args: ["setup", "build-meson", "--cross-file", meson],
});
commandRun({
  name: "configure-autotools",
  tool: "./configure",
  env: linux.autotools,
  args: ["--host", linux.target],
});
```

Run the selected command, for example `anvix run :configure-cmake`. Use a fresh build directory when changing the target. These configurations use Zig from PATH. Pass [native libraries and a sysroot](/en/cpp/) to the consuming action to set up compiler and pkg-config search paths.

### Rust-only builds

For a single Rust binary or library you can also select cargo-zigbuild directly. Set the target on the rule or pass `--target`.

```ts
import { zigbuild } from "anvix/cargo";
import { rust } from "anvix/rust";

rust.binary({
  name: "demo",
  target: "x86_64-unknown-linux-gnu",
  builder: zigbuild({ glibc: "2.35" }),
});
```

For one-off builds use `anvix build --target x86_64-unknown-linux-gnu --zig --glibc 2.35` or `--target x86_64-unknown-linux-gnu.2.35 --zig`. The CLI baseline also applies to Zig and Zig C/C++ and must agree with rule settings. For multi-platform projects condition the setting on `target.os === "linux" && target.abi === "gnu"`. Check prebuilt shared libraries separately.

## Backend behavior

| Rule  | Behavior                                                                                                                                                                                                                                                          |
| ----- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Cargo | Passes `--target` to Cargo and rejects conflicting rule targets. `--zig` uses cargo-zigbuild and still locates artifacts via Cargo JSON.                                                                                                                          |
| C/C++ | Uses Clang `--target` for preprocessing and compilation, ar for archives and LLD for linking. Supply target headers and libraries using `native.sysroot`. `--zig` switches to zig cc, zig c++ and zig ar. Shared libraries follow Linux naming. |
| Lisette | Maps the triple to `lis build --target GOOS/GOARCH` using the Go mapping below. Disables CGO and rejects conflicting rule targets. |
| Go    | `goBinary` and discovered projects set GOOS, GOARCH and CGO_ENABLED=0 from the triple. Only pure Go cross-builds work.                                                                                                                                            |
| Zig   | `zigBinary` passes `-target` and build.zig projects receive `-Dtarget`. For example, aarch64-unknown-linux-gnu maps to aarch64-linux-gnu.                                                                                                                         |

## Host and target platforms

Import read-only values from `anvix/platform` in `BUILD.ts` or a rule module. Run `anvix tsconfig` after upgrading to refresh editor completion.

- `host` describes the platform running Anvix. `target` follows the graph's `--target` selection and defaults to `host`. Both expose `os`, `arch`, `abi` and the complete `triple`. For example, `x86_64-pc-windows-gnu` has OS `windows` and ABI `gnu`.
- `config.profile` is `debug` or `release`. `config.package` is the package path. `config.cross` records an explicit `--target`, even when it matches the host. `config.zig` reflects the CLI flag. A rule's own builder or target does not change these values.

The generator builds and runs on the host. Its generated C source compiles for the target.

```ts
import { genRule } from "anvix/core";
import { binary as ccBinary, library as ccLibrary } from "anvix/cc";
import { config, host, target } from "anvix/platform";

const generator = ccBinary({ name: "generator", srcs: ["generator.c"] });
const generated = genRule({
  name: "source",
  tool: generator,
  args: ["{out}", config.cross ? target.triple : host.arch],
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

In the Anvix repository root, install target standard libraries for the pinned nightly. This example uses Zig 0.17.1 and cargo-zigbuild 0.24.1.

```sh
rustup target add x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu
./anvix build --target x86_64-pc-windows-gnu --zig //release:archive
./anvix build --target aarch64-apple-darwin --zig //release:archive
./anvix build --target x86_64-apple-darwin --zig //release:archive
./anvix build --target aarch64-unknown-linux-gnu --zig //release:archive
```

Use `:anvix` for just the executable. For `//release:archive`, Anvix builds a host packaging tool that runs `bundle --binary` to copy the target executable and license. The last line prints the cache path to `anvix-<triple>.tar.gz`. These local builds use the glibc baseline from the root BUILD file. The [release workflow](/en/distribution/) sets its own baseline and builds directly with Cargo.

macOS and Windows support is experimental. Both run in the foreground by default and reject explicit Linux daemon requests. Windows manages services with Job Objects and rehashes files to verify caches. Linux retains inotify, reflink and daemon optimizations.

For Linux-to-macOS builds, the root `BUILD.ts` uses target-specific Rust linker flags to load text stubs from `crates/anvix-platform/darwin/`. They declare CoreFoundation, CoreServices and Security symbols for tsrs file watching and TLS verification. macOS provides the implementations at runtime. Review imports after tsrs or TLS upgrades. Other Apple framework consumers may need a full SDK.
