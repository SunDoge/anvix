---
title: TypeScript type checking
---

## Names and imports

Build script functions and properties use camelCase. Call globals directly or import shorter names from language modules. Both forms reference the same functions with identical argument and return types.

```ts
import { binary, library } from "anvix/cc";
import { binary as rustBinary } from "anvix/cargo";

const math = library({ name: "math", srcs: ["math.cpp"] });
binary({ name: "demo", srcs: ["main.cpp"], deps: [math] });
rustBinary({ name: "cli", package: "cli" });
```

| Module                                                | Exported rules                              |
| ----------------------------------------------------- | ------------------------------------------- |
| `anvix/cc`                                            | `binary`, `library`, `shared`, `test`       |
| `anvix/cargo`                                         | `workspace`, `binary`, `library`, `test`    |
| `anvix/uv`                                            | `workspace`, `sync`, `wheel`, `run`, `test` |
| `anvix/lisette` | `binary`, `library`, `check`, `test` |
| `anvix/go`, `anvix/zig`, `anvix/dart`, `anvix/dotnet` | `binary`, `test`                            |
| `anvix/java`                                          | `binary`                                    |
| `anvix/proto`                                         | `descriptor`                                |

When upgrading, rename `cc_binary` to `ccBinary`, `config_setting` to `configSetting`, `filegroup` to `fileGroup` and `genrule` to `genRule`. The old functions have been removed. Labels, query kinds and JSON fields stay unchanged. Find `ccBinary` targets with `anvix query --kind cc_binary`. Run `anvix tsconfig` after upgrading to refresh editor settings.

## Scope and runtime

tsrs checks each package entry point together with all `.ts` files under `rules/`, including unused modules and declarations. Keep shared functions there and import them by relative path, for example `import { filters } from "./rules/video.ts"`. Only TypeScript is allowed in this directory. Avoid `@ts-nocheck`, `@ts-ignore` and `@ts-expect-error` in build declarations.

Both entry points use the embedded [compiler options](https://github.com/SunDoge/anvix/blob/main/template.json) with the [rule SDK](https://github.com/SunDoge/anvix/blob/main/sdk/core.ts) or [Cargo declarations](https://github.com/SunDoge/anvix/blob/main/sdk.d.ts). Project tsconfig files and local declarations cannot override strict mode, checked indexed access, exact optional properties or declaration checks. Explicit `any` and assertions follow TypeScript semantics. Anvix runs tsrs in process with a virtual filesystem containing the package scripts, built-in settings, SDK and standard library. QuickJS can import only modules emitted by that compilation. Anvix caches the ESM by inputs, compiler options, SDK and CLI fingerprint, and evaluates it for each analysis. All selected packages and dependencies must pass analysis before scheduling actions.

Scripts use ES2022 by default. The CLI compresses built-in declarations per file and decompresses them on first use for reuse within the process. Type checking needs no npm install or network access. Standalone `anvix tsrs --` accepts `--lib` for DOM, WebWorker and other declarations.

## Incremental file checks

After compilation Anvix saves tsrs `.tsbuildinfo` alongside ESM output. A full package hit loads modules directly. On edits, tsrs uses contents, imports and type signatures to recheck affected files and reuse diagnostics and unchanged output elsewhere. Global declarations can invalidate the whole package. Adding, deleting or moving workspace files triggers analysis and glob expansion.

The daemon, watch mode and standalone CLI share a workspace cache. Type errors preserve the last successful state. Unrecoverable corruption forces a full check. File lists, SDK, compiler options and CLI must match for reuse. `anvix clean` clears incremental state.

`anvix trace show` counts checked and reused files including the SDK but excluding standard libraries. In `anvix trace json`, per-file `ts-check` events report `checked` or `reused` diagnostics. See `frontend` for timing. Full package hits emit no file events.

## Split project rules into modules

Put custom modules in the current package's `rules/` directory and export their functions. For example, wrap compiler flags and a target declaration together.

```ts title="rules/native.ts"
export function nativeApp(name: string, srcs: readonly string[]) {
  return ccBinary({ name, srcs, flags: ["-Wall"] });
}
```

```ts title="BUILD.ts"
import { nativeApp } from "./rules/native.ts";

const app = nativeApp("hello", ["main.cpp"]);
```

In Anvix itself, `sdk/` contains the built-in rules and `rules/` holds project-specific rules. The CLI ships `sdk/modules/` for imports such as `import { rust } from "anvix/rust"` in `WORKSPACE.ts` or `BUILD.ts`. It combines remaining globals into one script. The `rules.ts` generated by `anvix init` is an editor copy. Editing it has no effect on builds. Put custom rules in `rules/`.
