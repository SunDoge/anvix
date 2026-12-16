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

## Native libraries and sysroots

Use `anvix/native` to share inputs across C, C++, Cargo and custom actions. This example assumes a trusted, tracked `sdk.tar` containing a marker named `ready`, a complete target filesystem under `root/`, and OpenSSL headers and archives in `include/` and `lib/`. The Cargo package has a binary named `client`. Each provider can use a separate SDK artifact. All paths are relative to the directory containing its marker.

```ts title="BUILD.ts"
import * as cc from "anvix/cc";
import { genRule } from "anvix/core";
import { native } from "anvix/native";
import { rust } from "anvix/rust";

const sdk = genRule({
  name: "sdk",
  tool: "tar",
  srcs: ["sdk.tar"],
  args: ["xf", "sdk.tar", "-C", "{dir}"],
  out: "ready",
});
const sysroot = native.sysroot({
  sdk,
  directory: "root",
  includeDirs: ["usr/include"],
  libraryDirs: ["usr/lib"],
});
const crypto = native.library({
  sdk,
  linkage: "static",
  files: ["lib/libcrypto.a"],
  linkFlags: ["-ldl", "-pthread"],
});
const ssl = native.library({
  sdk,
  linkage: "static",
  files: ["lib/libssl.a"],
  includes: ["include"],
  deps: [crypto],
});
const inputs = { sysroot, libraries: [ssl] };
cc.binary({ name: "probe", srcs: ["probe.c"], native: inputs });
rust.binary({ name: "client", native: inputs });
```

- Set `native.sysroot` on each rule that needs the target filesystem. The compiler and linker receive `--sysroot`. Set the target and compiler separately. Zig keeps its bundled libc, so use `includeDirs` and `libraryDirs` for additional target paths. If the SDK only contains third-party libraries, omit the sysroot.
- `static` takes exact `.a` paths. For shared libraries use `linkage: "shared", files: ["lib/libfoo.so.1"]`. For headers use `linkage: "headers", includes: ["include"]`. Files must exist. A missing static library never selects a shared one. Give shared libraries a SONAME and declare [runtime packaging](/en/packaging/) separately.
- Each library precedes its `deps` at link time. Provider `linkFlags` follow the library files. A `cc.library` forwards native dependencies to its consumers. Cargo passes files and sysroot arguments to the final target through `cargo rustc` or the explicitly chosen Zig builder. Build scripts can use `TARGET_CFLAGS` and `TARGET_CXXFLAGS`.
- SDK edges participate in visibility, build order, cache invalidation and `compdb`. Include all consumed directories in the producer’s `publish` list if it has one.

### External tools

For `genRule` and command actions, the following placeholders expand to separate arguments, preserving paths that contain spaces. Use `-DCMAKE_SYSROOT={sysroot}` for CMake.

```ts
genRule({
  name: "external",
  tool: "cc",
  native: inputs,
  srcs: ["probe.c"],
  args: ["{native:cflags}", "probe.c", "{native:ldflags}", "{native:libs}", "-o", "{out}"],
  out: "external",
});
```

Tools that use environment variables receive `CFLAGS`, `CXXFLAGS`, `LDFLAGS` and `LIBS`. Use argument placeholders when a tool ignores these variables. A sysroot sets `PKG_CONFIG_SYSROOT_DIR` and replaces host pkg-config search paths. Its `pkgConfigDirs` defaults to `usr/lib/pkgconfig` and `usr/share/pkgconfig`. Add multiarch directories explicitly. Library `pkgConfigDirs` populate `PKG_CONFIG_PATH`. A sysroot does not sandbox arbitrary build scripts.
