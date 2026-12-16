---
title: C and C++
---

```sh
mkdir hello
anvix init hello
anvix run hello
anvix compdb hello --debug
anvix clean hello
```

In an empty directory, `init` creates `main.cpp`, `BUILD.ts` and `tsconfig.json`. In an existing non-Cargo source directory it writes just the build declaration and editor files. It refuses to overwrite existing files. `clean` removes local action caches, content-addressed storage and fingerprints while preserving sources, Cargo outputs and the launcher.

```ts
import { glob } from "anvix/core";
import { binary as ccBinary, library as ccLibrary, test as ccTest } from "anvix/cc";
const math = ccLibrary({
  name: "math",
  srcs: glob(["math/**/*.cpp"], ["math/**/*_test.cpp"]),
  publicIncludes: ["math/include"],
});
ccBinary({ name: "app", srcs: ["main.cpp"], deps: [math], standard: "c++20" });
ccTest({ name: "unit", srcs: ["test.cpp"], deps: [math] });
```

- `ccLibrary` builds a static library, `ccShared` a shared library, and `ccBinary` and `ccTest` executables. GCC/G++ preprocess each file, Rayon parallelizes compilation, `ar` archives objects and G++ links them. For supported GCC and Clang invocations the daemon tracks transitive headers, including system headers, with `-MD`. It verifies object files and skips preprocessing when fingerprints, relevant directories and workspace layout are unchanged. New shadowing headers trigger resolution again. Zig, special driver flags, time macros and unreadable dependency files force preprocessing. Shared libraries use local cache paths. Account for runtime dependencies when moving a binary.
- `includes` applies locally. `publicIncludes` also propagates to consumers. Set compiler options in `flags` and linker options in `linkFlags`. `--debug` uses `-g -O0` and the default `--release` uses `-O2 -DNDEBUG`.
- `compdb` writes `compile_commands.json` at the workspace root and builds generated sources as needed. Run it again after adding or removing sources.
- `glob(include, exclude?)` returns paths in sorted order, skipping subpackages, independent workspaces, symlinks and caches. Each analysis expands globs again, so matching files can come and go without editing `BUILD.ts`.
