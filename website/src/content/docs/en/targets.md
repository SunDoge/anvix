---
title: Targets, labels and rules
---

## Reference a target

A label combines a package path and a target name. Each package uses either `BUILD.ts` or `BUILD.tyl`. From the workspace root you can use these forms.

| Label            | Selection                                             |
| ---------------- | ----------------------------------------------------- |
| `:hello`         | `hello` in the root package, also written `//:hello`  |
| `//lib:greeting` | `greeting` declared in `lib/BUILD.ts`                 |
| `//lib:all`      | All targets in `lib` eligible for the current command |
| `//lib/...`      | `lib` and its subpackages                             |
| `//...`          | The whole workspace                                   |

Commands default to the current workspace. Pass a project directory after the command and program arguments after `--`, as in `anvix run examples/graph :hello -- world`. You can omit the colon for a root target unless it conflicts with a directory name.

Recursive scans skip hidden directories, `node_modules`, `target` and nested workspaces marked with `.anvixroot`.

Use `//lib/...` with `build`, `test`, `check` and [dependency queries](/en/cli/#query-dependencies) to select packages containing `BUILD.ts` or `BUILD.tyl` under `lib`. Scans skip symlinks. Selection limits roots, so their dependencies can still come from other packages.

## Build with Tyle

A package can use a single `BUILD.tyl`. Anvix injects the types, checks the public entry signature and calls it in a fuel-limited VM with a fixed set of read-only host functions. The returned rules enter the same graph as TypeScript targets. Both languages can reference each other using labels. When both files exist, Anvix selects `BUILD.ts` by default. Set `ANVIX_FRONTEND=tyle` to select `BUILD.tyl` or `ANVIX_FRONTEND=ts` to explicitly select TypeScript. Packages with a single build file always use it. Only the selected file is checked and evaluated. If it fails, the build stops.

```rust
import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let info = core::Rule::WriteFile {
        name: "info",
        out: "target.txt",
        content: ctx.target,
    };
    return Vec<core::Rule>(info, core::Rule::Alias { name: "default", actual: ":info" });
}
```

```sh
anvix tyle sdk
anvix tyle check BUILD.tyl
anvix tyle fmt --check BUILD.tyl WORKSPACE.tyl
anvix tyle fmt BUILD.tyl
anvix check
anvix build :default
```

The context exposes `package`, `host`, `target`, `host_os`, `target_os`, `target_arch`, `target_abi`, `target_env_key`, `cross`, `release` and `zig`. The first check validates the file without running the entry point. The second evaluates rules and checks the graph. The VM declares actions. Tools run as ordinary Anvix actions with the user's permissions, so review build files before building.

See the [Tyle SDK guide](/en/tyle/) for workspace providers and rule constructors. Use `anvix tyle sdk` for exact fields. Configure your editor to run `anvix tyle lsp` over stdio from the workspace root. The embedded server loads the SDK for `BUILD.tyl`, `WORKSPACE.tyl` and imported rule modules. No separate Tyle installation or initialization options are needed. For a standalone `tyle lsp` server, pass the output of `anvix tyle sdk --lsp` as `initializationOptions`.

`anvix tyle fmt` formats files in place. A directory argument selects only its immediate `.tyl` files. With no paths, it uses the current directory. `--check` prints paths that need formatting and exits with status 1 without writing files.

The [example](https://github.com/SunDoge/anvix/blob/main/examples/tyle/BUILD.tyl) uses `cp` and `cmp` to demonstrate dependencies, packaging and tests.

### Import local rule modules

Use `import "local/rules/messages";` in `BUILD.tyl` to load the direct `.tyl` files in `rules/messages/` under that build file's directory. The last path segment becomes the local name, so you can call `messages::greeting()`. If that name is invalid or already in use, write `import "local/rules/messages" as greetings;`. Inside imported modules, `local` still refers to the directory containing `BUILD.tyl`. For packages that also use TypeScript, keep Tyle modules under a separate directory such as `build_rules/`.

```text
import "anvix/core";
// rules/messages/value.tyl

pub fn greeting() -> core::Rule {
    core::Rule::WriteFile { name: "greeting", out: "hello.txt", content: "hello" }
}
```

```text
import "anvix/core";
// BUILD.tyl
import "local/rules/messages";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    Vec<core::Rule>(messages::greeting())
}
```

Anvix tracks files and directories loaded through local imports. Editing, adding or removing a module file invalidates the cached graph. Module directories and source files must be real paths inside the build package. Imported modules use `import "anvix/core";` to reference the typed build SDK. Use `anvix tyle check BUILD.tyl` to check the full module graph. The language server loads the module graph, uses unsaved buffers for project diagnostics, and supports completion and go-to-definition for qualified members such as `messages::greeting`.

### Connect rules with typed artifacts

Constructors provide defaults. Return an output's `rule` to register the target, and use its `artifact` to refer to the output. Use `core::artifact_label(value)` when you need its label as a string. In a command, `core::input()` adds the artifact dependency and `core::output_arg()` refers to the current rule's output.

```text
import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let data = core::write_file(name: "data", out: "data.txt", content: "hello");
    let copy = core::gen_rule(name: "copy", tool: "cp", out: "copy.txt", args: Vec<core::Arg>(core::input(data.artifact), core::output_arg()));
    Vec<core::Rule>(data.rule, copy.rule)
}
```

With Tyle 0.2, optional rule parameters have typed defaults and dynamic collections use `Vec<T>`. Override selected fields directly with named parameters and inferred struct literals:

```text
import "anvix/core";
import "anvix/rust";
let copy = core::gen_rule(name: "copy", tool: "cp", out: "copy.txt", args: [core::arg("{src:0}"), core::output_arg()],
    options: .{ inputs: .{ sources: ["input.txt"] } });
let app = rust::binary(.{ name: "app", locked: true });
```

Existing `core::gen_rule_with`, `rust::binary`, and `package::archive_tree_with` builders can also override defaults. `core::paths_env` builds library search paths from artifacts and resolves them against the declared dependencies. The editor completes SDK constructors, `Arg::…` variants, and options on constructor chains.

### Build and package Linux applications

Set `GenRule.env` and `GenRule.publish` for native SDK actions. Pass generated targets in `RustBinary.deps` and use `CargoFreshness::DepInfo` to check freshness using Cargo dependency information. A `ZigLinuxToolchain` supplies both `zig_autotools(toolchain)` for C/C++ commands and `CargoBuilder::ZigToolchain` for Cargo.

Use `LinuxApp` with explicit library bundles, system and exclusion lists, a pinned `patchelf` target for relocation, and an optional `max_glibc`. Pass the resulting tree to `Archive` and `Deb`. `Archive.prefix` adds an enclosing directory, and `tree_prefix` places a tree at a path inside the package.

### Run both frontends

Anvix keeps parallel [root targets](https://github.com/SunDoge/anvix/blob/main/BUILD.tyl) and [release rules](https://github.com/SunDoge/anvix/blob/main/release/BUILD.tyl). Both expose `//:dist` and `//release:archive`. The repository launcher and CI default to Tyle. CI compares the plans for all five release targets.

```sh
./anvix check
./anvix test :rules
./anvix build :anvix
ANVIX_FRONTEND=ts ./anvix check
ANVIX_FRONTEND=ts ./anvix test :rules
```

Use `Rule::RustBinary` for explicit Cargo or Zigbuild selection and task-local environment variables. `Rule::ManualTest` runs only when requested. Return `Rule::RuleTest { name: "rules" }` to run the module's zero-argument `#[test]` functions returning `bool`. Each case runs in its own VM. Filter names with `-t`. Coverage is available for TypeScript only.

Set `ANVIX_TYLE_PROFILE=1` alongside `ANVIX_FRONTEND=tyle` to attach native profiler counters to build traces. Use `anvix trace show` for VM and binding times, heap capacity growth counts, bytes and time. Use `anvix trace json` for the raw counters. The profiler is off by default and requires trace recording.

Use `(0..count).map(make_rule).collect()` to generate a large `Vec<core::Rule>` in order. Repeated calls to `push` copy the array prefix on each append.

Choose `ArchiveFormat::TarGz`, `TarXz` or `Zip`. Each `ArchiveFile` maps a source file or target label to a relative destination. Set `tree` to `Option<str>::None` for individual files. With `Option<str>::Some(label)`, the archive also includes files beside the generated marker, excluding the marker itself. List the executable separately when it serves as the marker.

Keep public labels stable and compare `anvix plan` and archive contents for each target when updating either implementation.

## Run the example

Run these commands from the Anvix repository root.

```sh
./anvix check examples/graph
./anvix query examples/graph //...
./anvix build examples/graph :hello
./anvix run examples/graph --debug :demo
./anvix test examples/graph //...
./anvix watch examples/graph :hello
```

Expect `Hello from Anvix`. While `watch` runs, edit `examples/graph/lib/message.txt` to see generation, compilation, archiving and relinking. Press Ctrl-C to exit.

- `check` recursively validates the workspace by default. `query` lists selected targets and transitive dependencies. `plan` prints the graph as JSON. All three analyze without running project build actions. Duplicate targets, unknown references and cycles are errors.
- Import `workspace` from `anvix/cargo` to load a Cargo workspace, or import `binary`, `library` and `test` to declare individual targets. See [Cargo integration](/en/cargo/).
- `genRule` runs a tool in the package directory. Each `args` entry is one argument. Use `{src:0}`, `{dep:0}`, `{out}`, `{dir}` and `{profile}` for an input, dependency artifact, output file, action directory and Cargo profile. See [lib/BUILD.ts](https://github.com/SunDoge/anvix/blob/main/examples/graph/lib/BUILD.ts).
- `commandTest` accepts artifacts as tools or arguments. It runs after its dependencies succeed and fails on a nonzero exit. Set `manual: true` to require explicit selection.
- Define custom rules with `rule<Options, Info>` from the [rule SDK](https://github.com/SunDoge/anvix/blob/main/sdk/modules/core.ts). Each `ctx.actions.run` creates a separately cached target. It defaults to the caller's name, so give intermediate actions unique names. A Provider can carry typed metadata and artifacts to other rules. Use a label for the primary artifact across packages. See the [distribution rule](https://github.com/SunDoge/anvix/blob/main/rules/distribution.ts).

## Share sources and entry points

In [examples/graph](https://github.com/SunDoge/anvix/blob/main/examples/graph/BUILD.ts), `anvix run examples/graph --debug :demo` follows the alias to `hello` and compiles it with `-Wall`.

```ts
import { alias, fileGroup } from "anvix/core";
import { configSetting, select } from "anvix/config";
import { binary as ccBinary } from "anvix/cc";
const debug = configSetting({ name: "debug", values: { profile: "debug" } });
const sources = fileGroup({ name: "sources", srcs: ["hello.cpp"] });
const hello = ccBinary({
  name: "hello",
  srcs: [sources],
  flags: select({ [debug]: ["-Wall"], "//conditions:default": [] }),
  deps: ["//lib:greeting"],
});
alias({ name: "demo", actual: hello });
```

`fileGroup` combines package paths, `glob()` results, generated files and other groups. In `srcs` and C/C++ `hdrs`, Anvix expands them in declaration order, removes duplicates and preserves each file's directory. Use `srcs: ["//assets:icons"]` across packages.

A standalone `"{srcs}"` in `args` passes each file as a separate argument, even with spaces in paths. `{src:0}` selects the first file. Building a group directly or referencing it in `deps` yields a `files.json` manifest.

File placeholders use the tool host’s path separators. On Windows, `/DICON={src:3}` can expand to `/DICON=packaging\icons\app.ico`. Linux keeps `/` when packaging a Windows application. Other argument text, URLs and literal script bodies stay unchanged.

An `alias` accepts a target object or label as `actual`. Queries retain aliases and builds reuse the underlying artifact. Select an alias explicitly for `build`, `run` or `test` if its target supports the command. Bulk builds and tests skip aliases.

## Control package visibility

Set defaults at the top of `BUILD.ts`. They apply to subsequent declarations and individual targets may override them. Visibility defaults to public. Targets in the same package can always reference each other.

```ts
import { alias, packageDefaults, fileGroup, glob } from "anvix/core";
packageDefaults({ visibility: ["//visibility:private"] });
const internal = fileGroup({ name: "internal", srcs: glob(["*.h"]) });
alias({
  name: "headers",
  actual: internal,
  visibility: ["//:__pkg__", "//apps:__subpackages__"],
});
```

The root package, `apps` and its descendants can reference `headers` but cannot access `internal` directly. Every direct reference must pass visibility checks, including tools and cross-package conditions. Use `//visibility:public` and `//visibility:private` alone.

## Select attributes by configuration

`configSetting` requires at least one field in `values`. All fields must match.

- `os`, `arch` and `abi` default to the host and follow the target triple with `--target`. Host tools keep the host configuration.
- `target` matches an explicit, complete triple. `cross` records whether you passed `--target` and `zig` indicates Zig support is enabled.
- `profile` defaults to `"release"` and changes to `"debug"` with `--debug`.

Declare local conditions before using `select`. Define shared conditions in `platforms/BUILD.ts` and reference them by full label in another package.

```ts
import { configSetting } from "anvix/config";
// platforms/BUILD.ts
configSetting({ name: "linux", values: { os: "linux" } });
configSetting({ name: "linux_arm", values: { os: "linux", arch: "aarch64" } });
```

```ts
import { select } from "anvix/config";
import { binary as ccBinary } from "anvix/cc";
// app/BUILD.ts
const platform = select({
  "//platforms:linux": "linux.cpp",
  "//platforms:linux_arm": "linux_arm.cpp",
  "//conditions:default": "portable.cpp",
});
ccBinary({ name: "app", srcs: ["main.cpp", platform] });
```

On Linux AArch64 both conditions match. The branch with the additional architecture constraint wins. Equally specific matches with different results fail analysis. If nothing matches, Anvix uses `//conditions:default` or reports an error if absent. TypeScript checks every branch. Only the selected value reaches the rule. Cross-package conditions cannot form cycles and may nest up to eight packages deep.
