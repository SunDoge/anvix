---
title: TypeScript type checking
---

## Names and imports

Import every rule, type and provider explicitly in each file. Use `import type` for type-only dependencies. The CLI provides no ambient Anvix rules.

The compiler loads built-in SDK modules through imports, including type-only and transitive imports. It still checks every TypeScript file in the package’s `rules/` directory when checking `BUILD.ts`, even if no other file imports it.

During graph evaluation, reading `Date` (even to parse a fixed date) or `performance` and calling `Math.random()` raise errors. This applies to imported modules too. The runtime omits `WeakRef`, `FinalizationRegistry`, `Atomics` and `SharedArrayBuffer`. Put a fixed timestamp or seed in a versioned rule module, or declare a data file as an action input. The separate rule test runner has access to standard clock and random APIs.

```ts
import { binary, library } from "anvix/cc";
import { binary as rustBinary } from "anvix/cargo";

const math = library({ name: "math", srcs: ["math.cpp"] });
binary({ name: "demo", srcs: ["main.cpp"], deps: [math] });
rustBinary({ name: "cli", package: "cli" });
```

| Module                                                | Exported rules                              |
| ----------------------------------------------------- | ------------------------------------------- |
| `anvix/hash` | `blake3`, `sha256`, `sha512` |
| `anvix/core` | `genRule`, `glob`, `fileGroup`, `alias`, `packageDefaults`, `rule`, `toolBuild`, `commandRun`, `commandTest`, `Artifact`, `Executable`, `Provider`, `Label` |
| `anvix/npm` | `npm` |
| `anvix/test` | `ruleTest`, `test`, `it`, `describe`, `expect`, `mock`, `spyOn` |
| `anvix/testing` | `analyze` |
| `anvix/config` | `configSetting`, `select` |
| `anvix/platform` | `host`, `target`, `config` |
| `anvix/workspace` | `workspace`, `jsWorkspace`, `packageScript`, `cache` |
| `anvix/scripts` | `scriptRun`, `scriptTest` |
| `anvix/unsafe` | `unsafe` |
| `anvix/http` | `http.file`, `http.archive` |
| `anvix/native` | `native.prebuilt`, `native`, `library`, `sysroot` |
| `anvix/cc`                                            | `binary`, `library`, `shared`, `test`       |
| `anvix/docker`                                        | `docker.file`, `build`, `save`, `archive`    |
| `anvix/cargo`                                         | `workspace`, `binary`, `library`, `test`    |
| `anvix/uv`                                            | `workspace`, `sync`, `wheel`, `run`, `test` |
| `anvix/lisette` | `binary`, `library`, `check`, `test` |
| `anvix/zig` | `zig`, `toolchain`, `binary`, `test` |
| `anvix/go`, `anvix/dart`, `anvix/dotnet` | `binary`, `test`                            |
| `anvix/java`                                          | `binary`                                    |
| `anvix/proto`                                         | `descriptor`                                |

To migrate an existing name, use an alias such as `import { binary as ccBinary } from "anvix/cc"`. Inside `rules/*.ts`, import types with `import type { Artifact, Provider } from "anvix/core"`. Lowercase `build.ts` imports `build` from `anvix/legacy`. Run `anvix tsconfig` to refresh editor settings.

## Temporary Bash rules

For a tool without a dedicated provider, declare its commands inside `unsafe`. The callback runs synchronously during analysis and can return an artifact. Bash runs only when its target executes, with the current user's permissions and the package as its working directory. This block marks code for review and replacement. It provides no sandbox and does not restrict existing command APIs.

```ts title="BUILD.ts"
import { unsafe } from "anvix/unsafe";
import { commandRun } from "anvix/core";

const report = unsafe(({ bash }) => {
  const prepare = bash.build({ name: "prepare", script: "mkdir -p work" });
  bash.test({ name: "verify", file: "scripts/verify.sh" });
  bash.run({ name: "inspect", script: 'ls -la "$1"', args: ["work"] });
  return bash.build({
    name: "report",
    after: [prepare],
    script: 'wc -l < "$1" > "$ANVIX_OUT"',
    srcs: ["README.md"],
    args: ["{src:0}"],
    out: "lines.txt",
  });
});

commandRun({ name: "show", tool: "cat", args: [report] });
```

```sh
anvix run :show
anvix run :inspect
anvix test :verify
```

- Choose either inline `script` or a package-relative `file`. Both run with `bash -euo pipefail`. The file itself is tracked automatically. Pass data and artifacts via `args` and quote `"$1"` or `"$@"`. Avoid interpolating data into shell code. Anvix expands placeholders in arguments, leaving script text intact. Prefix a string argument with `{literal}` to suppress expansion.
- `bash.build` runs each time the target is built. Without `out` it returns a step for `after`. With `out`, write the artifact to `"$ANVIX_OUT"`. Add `package: true` to export it with `anvix package`. Use `bash.run` for operations that should only happen on request.
- `bash.generate` requires `out` and enables caching. Use it only for deterministic generators with all inputs declared. Anvix cannot discover arbitrary file reads, external tools or inherited environment variables in a shell script. Keep the returned artifact as the interface when replacing the block with a typed rule.

## Use a binary as a tool

The binary rules for Rust, C/C++, Go, Zig, Dart, Lisette, Java and .NET return an `Executable`. This extends `Artifact` with two methods, so a helper can accept a program built in any of these languages. For a custom tool build, declare an output and set `executable: true`.

```ts title="BUILD.ts"
import { type Executable } from "anvix/core";
import { binary } from "anvix/go";

function schemaTasks(generator: Executable) {
  generator.run({ name: "verify", args: ["verify"] });
  return generator.generate({
    name: "schema",
    srcs: ["schema.toml"],
    args: ["generate", "{src:0}", "--output", "{out}"],
    out: "schema.json",
  });
}

const schema = schemaTasks(binary({ name: "codegen", pkg: "./cmd/codegen" }));
```

Use `anvix run :verify` for an explicit invocation. Use `anvix build :schema` to generate a file and pass the returned Artifact to other rules. Declare all generator inputs for correct caching. Anvix uses the declared launcher for Java and .NET and builds generator dependencies for the host during cross-compilation. See [Cargo and xtask](/en/cargo/) for a Rust example.

## Use npm packages in build rules

Declare exact versions in `WORKSPACE.ts`. Import package roots in `BUILD.ts` or its `rules/**/*.ts` helpers. Workspace initialization runs first, so it cannot import these packages. Application dependencies remain separate.

```ts title="WORKSPACE.ts"
import { workspace } from "anvix/workspace";
import { npm } from "anvix/npm";

workspace({
  name: "demo",
  dependencies: [npm({ name: "ts-pattern", version: "5.8.0" })],
});
```

```ts title="BUILD.ts"
import { match } from "ts-pattern";
import { target } from "anvix/platform";
import { genRule } from "anvix/core";

const out = match(target.os)
  .with("windows", () => "demo.exe")
  .otherwise(() => "demo");

genRule({ name: "demo", tool: "cp", srcs: ["input"], args: ["{src:0}", "{out}"], out });
```

Run `anvix check` and commit `anvix.lock`. Run `anvix tsconfig` after changing dependencies to refresh the editor declarations. Both commands resolve dependencies. Anvix checks the registry SHA-512 before using a tarball, caches it in the action cache and includes the pins in the compiler cache key. Use `ANVIX_LOCKED=1` in CI. With a warm cache, add `ANVIX_OFFLINE=1` to prohibit downloads.

The first version supports standalone ESM packages with bundled declarations, including scoped names. Only relative imports within the same package are available to package code. CommonJS, Node built-ins and types, subpath imports, transitive dependencies and installation scripts are unsupported. No Node.js or Bun installation is required. The optional `registry` field selects an HTTPS registry serving SHA-512 metadata and same-origin tarballs without redirects. Only import packages you trust.

### Validate configuration with Valibot

Add this entry to `workspace({ dependencies: [...] })` in `WORKSPACE.ts`. Anvix allows peers marked optional in the package manifest, including Valibot’s TypeScript peer. Required peers still fail resolution.

```ts title="WORKSPACE.ts"
import { workspace } from "anvix/workspace";
import { npm } from "anvix/npm";

const valibot = npm({ name: "valibot", version: "1.6.0", opaqueTypes: ["Blob", "File"] });
workspace({ name: "demo", dependencies: [valibot] });
```

The `opaqueTypes` option imports type names into the package’s root declaration only. It keeps declaration checking enabled without adding globals or browser APIs. Use data validators in QuickJS. Avoid `v.blob()`, `v.file()` and `v.url()`, which require unavailable constructors.

```ts title="BUILD.ts"
import * as v from "valibot";

const Config = v.strictObject({
  name: v.pipe(v.string(), v.nonEmpty()),
  debug: v.optional(v.boolean(), false),
});

type Config = v.InferOutput<typeof Config>;
const config: Config = v.parse(Config, { name: "demo" });
```

## Read build configuration

Using the Valibot dependency above, read the workspace version from the package’s Cargo.toml. Here `release/channel.json` contains a JSON string such as `"stable"`. Both readers return `unknown` by default. Pass a decoder to infer its return type.

```ts title="BUILD.ts"
import * as v from "valibot";
import { readToml } from "anvix/toml";
import { readJson } from "anvix/json";
import { join } from "anvix/path";
import { satisfies } from "anvix/semver";
import { blake3 } from "anvix/hash";

const Manifest = v.object({
  workspace: v.object({ package: v.object({ version: v.string() }) }),
});
const manifest = readToml("Cargo.toml", (data) => v.parse(Manifest, data));
const version = manifest.workspace.package.version;
const channel = readJson(join("release", "channel.json"), (data) => v.parse(v.string(), data));
if (!satisfies(version, "^1.0")) throw new Error(version);
const releaseId = blake3(JSON.stringify([version, channel]));
```

Anvix tracks both files during analysis and repeats analysis on the next build if either changes. Paths resolve from the current build package, even inside a shared rule. Readers accept regular UTF-8 files inside the package up to 8 MiB each. TOML dates and times become strings. TOML integers outside the JavaScript safe range raise an error.

`anvix/path` provides `join`, `normalize`, `relative`, `dirname`, `basename` and `extname` for slash-separated relative paths without accessing the filesystem. `satisfies` uses Cargo requirements. `compare` ignores build metadata and returns -1, 0 or 1.

## Hash text and bytes

The native Rust helpers in `anvix/hash` return lowercase hexadecimal strings. Strings are encoded as UTF-8. A `Uint8Array` hashes exactly the bytes in its view, including zero bytes. Passing a path hashes the path text. To export checksums for built files, use [anvix package](/en/packaging/).

```ts
import { blake3, sha256, sha512 } from "anvix/hash";

const bytes = new Uint8Array([0, 97, 98, 99, 0]);
const abc = bytes.subarray(1, 4);
const same = sha256(abc) === sha256("abc"); // true
const digest = sha512(bytes);
const key = blake3(abc);
```

## Scope and runtime

tsrs checks each package entry point together with all `.ts` files under `rules/`, including unused modules and declarations. Keep shared functions there and import them by relative path, for example `import { filters } from "./rules/video.ts"`. Only TypeScript is allowed in this directory. Avoid `@ts-nocheck`, `@ts-ignore` and `@ts-expect-error` in build declarations.

Both entry points use the embedded [compiler options](https://github.com/SunDoge/anvix/blob/main/template.json) with the [rule SDK](https://github.com/SunDoge/anvix/blob/main/sdk/modules/core.ts) or [Cargo declarations](https://github.com/SunDoge/anvix/blob/main/sdk.d.ts). Project tsconfig files and local declarations cannot override strict mode, checked indexed access, exact optional properties or declaration checks. Explicit `any` and assertions follow TypeScript semantics. Anvix runs tsrs in process with a virtual filesystem containing the package scripts, built-in settings, SDK, declared npm types and standard library. QuickJS can import the compiled modules and pinned npm code. Anvix caches the ESM by inputs, compiler options, SDK and CLI fingerprint, and evaluates it for each analysis. All selected packages and dependencies must pass analysis before scheduling actions.

Scripts use ES2022 by default. The CLI compresses built-in declarations per file and decompresses them on first use for reuse within the process. Projects using only the built-in SDK need no network access for type checking. Standalone `anvix tsrs --` accepts `--lib` for DOM, WebWorker and other declarations.

## Incremental file checks

After compilation Anvix saves tsrs `.tsbuildinfo` alongside ESM output. A full package hit loads modules directly. On edits, tsrs uses contents, imports and type signatures to recheck affected files and reuse diagnostics and unchanged output elsewhere. Global declarations can invalidate the whole package. Adding, deleting or moving workspace files triggers analysis and glob expansion.

The daemon, watch mode and standalone CLI share a workspace cache. Type errors preserve the last successful state. Unrecoverable corruption forces a full check. File lists, SDK, compiler options and CLI must match for reuse. `anvix clean` clears incremental state.

`anvix trace show` counts checked and reused files including the SDK but excluding standard libraries. In `anvix trace json`, per-file `ts-check` events report `checked` or `reused` diagnostics. See `frontend` for timing. Full package hits emit no file events.

## Split project rules into modules

Put custom modules in the current package's `rules/` directory and export their functions. For example, wrap compiler flags and a target declaration together.

```ts title="rules/native.ts"
import { binary as ccBinary } from "anvix/cc";

export function nativeApp(name: string, srcs: readonly string[]) {
  return ccBinary({ name, srcs, flags: ["-Wall"] });
}
```

```ts title="BUILD.ts"
import { nativeApp } from "./rules/native.ts";

const app = nativeApp("hello", ["main.cpp"]);
```

The CLI embeds the TypeScript modules in `sdk/modules/`. Keep project-specific modules in `rules/`. Editing generated editor files does not affect builds.

## Test build rules

Register test files explicitly in each package. The CLI checks all files under `rules/`, but only executes selected entries on `anvix test`. Set `manual: true` to require explicit selection by label. Tests run in QuickJS without Bun or Node.js.

```ts title="BUILD.ts"
import { glob } from "anvix/core";
import { ruleTest } from "anvix/test";

ruleTest({ name: "rules", srcs: glob(["rules/**/*.test.ts"]) });
```

```ts title="rules/archive.test.ts"
import { archive } from "anvix/package";
import { describe, expect, test } from "anvix/test";
import { analyze } from "anvix/testing";

describe("archive", () => {
  test.each([
    ["x86_64-pc-windows-msvc", "zip"],
    ["aarch64-apple-darwin", "tar.gz"],
  ])("%s format", (target, extension) => {
    const graph = analyze({
      target,
      build: () => archive({ name: "app", files: { "bin/app": "app" } }),
    });
    expect(graph.targets).toHaveLength(1);
    expect(graph.outputs).toContain(`app-${target}.${extension}`);
  });
});
```

```sh
anvix test :rules
anvix test //... -t windows
anvix test :rules --watch
anvix test :rules --coverage
```

`analyze(build)` captures the declarations emitted by a synchronous callback. Pass `{ target, build }` to temporarily change the target triple. Read `target` inside the callback or rule implementation. Values computed at module initialization keep their original values. The result contains declarations and explicit output paths before Rust resolves the dependency graph. No build actions run.

Each file gets a fresh VM. Files share the job pool. Within a file, tests run in registration order and can return promises. Use `test.skip`, `test.todo`, `describe.each`, `beforeAll`, `beforeEach`, `afterEach` and `afterAll`. Use `mock(fn)` to track calls and `spyOn(object, "method")` to wrap a method. Call `mockRestore()` on the spy after use.

- `-t` matches a regular expression against the full suite and test name, and skips non-rule targets.
- `--coverage` reports function entry counts for rule modules, excluding test entries and the SDK. Results are combined across files.
- `expect(value).toMatchSnapshot()` compares JSON data. Use `anvix test :rules -u` to create or update selected snapshots under `__snapshots__/rules/`. Review the changes before committing.
- The CLI reuses checked ESM. It executes the test cases again on every run.
