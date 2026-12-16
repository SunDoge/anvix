---
title: System toolchains
---

```sh
./anvix toolchains
./anvix toolchains --json
./anvix test :toolchains
```

The first two commands report tool names, paths and versions from the current directory and PATH. With mise shims, you see the shim path and actual command version. Inactive tools and failed probes are skipped. The tsrs entry reports the embedded TypeScript version and CLI path. Probes install nothing. The last command runs integration tests requiring local SDKs including .NET 10, a JDK, Go, Zig, Dart and several script runtimes.

## Pin versions per project

Declare toolchains in the root `WORKSPACE.ts`. The CLI embeds `anvix/*` modules with ESM imports and strict type checking. Run [anvix tsconfig](/en/editor/) for editor support without npm packages.

```ts
import { workspace } from "anvix/workspace";
import { bun } from "anvix/bun";
import { rust } from "anvix/rust";
import { rustup } from "anvix/rustup";

workspace({ name: "anvix", members: ["website", "benchmarks"] });
bun.toolchain({ version: "1.4.5" });
rust.toolchain({
  channel: "nightly",
  date: "2026-10-15",
  provider: rustup({
    profile: "minimal",
    components: ["rustfmt", "clippy"],
    targets: ["aarch64-unknown-linux-gnu"],
  }),
});
```

Providers export their own configuration types. Use `import type { RustupOptions } from "anvix/rustup"` and `satisfies RustupOptions` to check shared variables. Specify components, targets and installation profiles only in `rustup()`.

Inspect declarations and dependencies with `anvix plan //website:build`. Build only trusted projects. On-demand resolution may trigger installation when reading Cargo or Go metadata. Rust-only builds need no Bun. Undeclared tools use PATH.

- Rust defaults to rustup. Choose `version: "1.90.0"` or `channel`. Only nightly and beta accept dates. Missing components and cross targets are added automatically. Anvix sets `RUSTUP_TOOLCHAIN` only for child processes.
- Bun, Go and Python default to mise. The provider must be on PATH. Customize the package via `import { mise } from "anvix/mise"` and `mise({package: "..."})`. With mise, Bun accepts three-part versions and canary. Go accepts two or three parts. Both require three parts with system or archive.
- Import `system` from `anvix/system` to select a local command, optionally via `system({path: "/absolute/path/to/tool"})`. Anvix checks the reported version without installing anything.

```ts
import { workspace } from "anvix/workspace";
import { go } from "anvix/go";
import { system } from "anvix/system";

workspace({ name: "server" });
go.toolchain({ version: "1.26.0", provider: system() });
```

## Reuse Bazel toolchain metadata

This standalone example needs a prebuilt Anvix CLI, a supported host and network access for the first download. Add this to `WORKSPACE.ts`.

```ts
import { workspace } from "anvix/workspace";
import { python } from "anvix/python";
import { yq } from "anvix/yq";
import { bazel } from "anvix/providers/bazel";

workspace({ name: "demo" });
python.toolchain({ version: "3.13.2", provider: bazel.pythonStandalone() });
yq.toolchain({ version: "4.45.2", provider: bazel.yq() });
```

Create `BUILD.ts` in the same directory.

```ts
import { commandRun } from "anvix/core";
commandRun({ name: "python", tool: "python3", args: ["--version"] });
commandRun({ name: "yq", tool: "yq", args: ["--version"] });
```

```sh
anvix run :python
anvix run :yq
ANVIX_OFFLINE=1 ANVIX_LOCKED=1 anvix run :python
```

Anvix verifies pinned [rules_python 1.6.3](https://github.com/bazel-contrib/rules_python/blob/1.6.3/python/versions.bzl) and [bazel-lib 2.22.5](https://github.com/aspect-build/bazel-lib/blob/v2.22.5/lib/private/yq_toolchain.bzl) metadata and reads only literal dictionaries in version tables. These snapshots define available versions and platforms. Standalone Python distributions use SHA-256 and yq uses SHA-384. This requires no Bazel installation or third-party Starlark execution. `python.toolchain()` matches both `python` and `python3`.

## Custom binary archives

`archive()` accepts mirrors, an executable path inside the archive and one of `sha256`, `blake3` or `integrity` (`sha384-...`). Replace the URL and 64-digit hexadecimal digest below.

```ts
import { workspace } from "anvix/workspace";
import { archive } from "anvix/providers/archive";

workspace({ name: "protocols" });
const protoc = archive({
  urls: ["https://example.org/protoc.zip"],
  sha256: "<replace with verified SHA-256>",
  executable: "bin/protoc",
});
protoc.toolchain({ name: "protoc", version: "30.2" });
```

Register generic tools via `mise().toolchain({name, version})`, `system().toolchain({name, version})` or archives. Use dedicated modules for built-in languages.

HTTPS, HTTP and local file URLs are supported. Anvix infers ZIP, tar, tar.gz or a single file from the first URL unless you specify `format`. Verification precedes extraction. Escaping paths and ZIP symlinks are rejected. Internal tar links become regular copies. Verified downloads use the [global cache](/en/cache/) when enabled and `.anvix/downloads` otherwise. `ANVIX_OFFLINE=1` disables network access for the built-in downloader. External mise, rustup and package managers have independent network settings.

## Lock resolved tools

On first resolution Anvix generates `anvix.lock` in the root, recording versions, declaration digests and executable BLAKE3 hashes per host. Commit this file. An executable change under an unchanged declaration raises an error. Verify the source before removing that entry and resolving again. Declaration changes update corresponding entries. `ANVIX_LOCKED=1` blocks additions and updates. Locks do not cover every SDK file or system dynamic library. Download digests verify archives.

## Lisette

Run `anvix build` and `anvix test` next to `lisette.toml` without a build script. Use `anvix init` to customize the generated rules. To pin both tools in `WORKSPACE.ts`, declare the Lisette compiler and its Go backend.

```ts
import { workspace } from "anvix/workspace";
import { go } from "anvix/go";
import { lisette } from "anvix/lisette";

workspace({ name: "demo" });
lisette.toolchain({ version: "0.13.2" });
go.toolchain({ version: "1.27.4" });
```

The default mise package is `lisette` and the executable is `lis`. You can also supply a system or archive provider. In `BUILD.ts`, declare separate targets for compilation, static checks and tests.

```ts
import { lisette } from "anvix/lisette";

lisette.binary({ name: "app", target: "linux/amd64", goFlags: ["-trimpath"] });
lisette.check({ name: "check", denyWarnings: true });
lisette.test({ name: "test" });
```

Run `anvix test` for both checks and tests. The default inputs are `lisette.toml` and `src/**/*.lis`. When overriding `srcs`, include these and any local Go dependencies. Each `goFlags` item is one argument. Anvix owns the binary output path. Use `lisette.library` for projects without a main function. It verifies the library without producing an executable. Omit `target` for native builds or use the [CLI target triple](/en/cross/).

## Project discovery

Existing BUILD.ts or build.ts declarations take precedence. Otherwise Anvix checks Cargo.toml, pyproject.toml and then these layouts in order. Both automatic rules and `anvix init` scripts undergo strict tsrs checks. Inspect targets with `anvix query` and commands with `anvix plan`. Combine rules in BUILD.ts for mixed projects.

| Toolchain       | Discovery and defaults                                                                                                                      | BUILD.ts rules                        |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------- |
| Lisette | lisette.toml with src/main.lis builds :app. Libraries use :build. Both provide :check and :test | lisetteBinary, lisetteLibrary, lisetteCheck, lisetteTest |
| Go              | go.mod uses go list to find main packages. Root maps to :app and cmd/server to :cmd.server. Tests run go test ./...                         | goBinary, goTest                      |
| Zig             | build.zig uses zig build, zig build run and zig build test. Define run and test steps in the project. Also accepts main.zig or src/main.zig | zigBinary, zigTest                    |
| Dart            | pubspec.yaml or main.dart compiles bin/*.dart and main.dart. A test/ directory enables tests                                                | dartBinary, dartTest                  |
| .NET            | Root .csproj, .fsproj or .vbproj uses dotnet build, run and test. Running requires an executable project                                    | dotnetBinary, dotnetTest              |
| Java            | Main.java or src/Main.java defaults to Main in the unnamed package                                                                          | javaBinary accepts qualified names    |
| Node, Bun, Deno | Maps deno.json tasks or package.json scripts for build, start and test. packageManager or lockfiles select npm, pnpm or Bun                 | packageScript, scriptRun, scriptTest  |
| Protobuf        | buf.yaml produces an image and lint test                                                                                                    | protoDescriptor uses protoc           |
| Single scripts  | main.ts, main.py, main.pl, main.tcl and main.sh use Node, Python 3, Perl, Tcl and Bash respectively                                         | scriptRun, scriptTest                 |
| C/C++           | Existing cc rules default to GCC. clang: true switches compiler and link driver                                                             | ccBinary, ccLibrary, ccShared, ccTest |

This workspace compiles Go, Java and C++ programs and tests the Go output with Bun.

```ts
import { glob } from "anvix/core";
import { scriptTest } from "anvix/scripts";
import { binary as ccBinary } from "anvix/cc";
import { binary as goBinary, test as goTest } from "anvix/go";
import { binary as javaBinary } from "anvix/java";
const server = goBinary({ name: "server", pkg: "./cmd/server" });
goTest({ name: "go.test" });
javaBinary({ name: "client", mainClass: "app.Main", srcs: glob(["client/**/*.java"]) });
ccBinary({ name: "native", clang: true, srcs: ["native.cpp"] });
scriptTest({ name: "integration", runtime: "bun", entry: "tests/client.ts", args: [server] });
```

- External compilers track their own dependencies. `toolBuild` invokes its tool every build. With `out`, Anvix caches the main file and companion files by content and returns an Artifact for downstream use. Java .class and .NET .dll files use their respective runtimes. Set `assembly` on dotnetBinary when the assembly and project names differ.
- Without `out`, the tool manages outputs and build prints the working directory. These tasks and commandRun cannot serve as artifact dependencies. commandRun and scriptRun accept additional arguments after `--`. Projects configure their own runtime type checking for script entry points.
- Ordinary package scripts assume installed dependencies. Discovery recognizes only the listed layouts and scripts. It does not resolve full Gradle, Maven or frontend monorepo graphs.
