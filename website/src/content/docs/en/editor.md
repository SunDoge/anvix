---
title: Editor setup and completion
---

If a build succeeds but your editor can't find `library` or `jsWorkspace`, make sure its TypeScript project includes the script and the Anvix rule definitions. Run this at the repository root.

```sh
anvix tsconfig
```

Use `anvix tsconfig path/to/project` to scan another directory. The command reads files and generates configuration without executing scripts. Run it again after adding packages or upgrading the CLI.

## Isolated package checks

The root configuration includes `WORKSPACE.ts`. Generated `paths` map `anvix/*` to the TypeScript sources of built-in modules, so you can jump to definitions from imports such as `import { rust } from "anvix/rust"`. Each package with a `BUILD.ts` gets its own `tsconfig.json` covering its script, `rules/**/*.ts` and the SDK. Two packages can each declare `const build`. Projects with `Cargo.toml` and lowercase `build.ts` use `anvix.d.ts`.

The CLI looks for an SDK matching its embedded version. Otherwise it writes a copy to `.anvix/editor/` in the scan root. If Git ignores `.anvix/`, regenerate it after cloning.

Open a script, type `import { library } from "anvix/cc"` or jump to the definition of `library`. If stale diagnostics persist, restart the TypeScript language service and check which project owns the file.

## Existing tsconfig.json files

Anvix updates unmodified generated files and the original starter template. It preserves custom configuration and writes `tsconfig.anvix.json` instead. If both files contain custom changes, the command fails.

Editors rarely select that alternate file automatically. Reference it with `extends` and check that the merged `files` and `include` cover application and build sources. To keep type environments separate, move targets to their own package or run a separate check with TypeScript installed.

```sh
tsc -p tsconfig.anvix.json
```

`anvix check` always uses the embedded strict configuration, regardless of editor settings.
