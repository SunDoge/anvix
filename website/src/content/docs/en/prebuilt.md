---
title: Prebuilt native dependencies
---

`native.prebuilt` separates pinned downloads, SDK extraction and consumers. The [GStreamer example](https://github.com/SunDoge/anvix/tree/main/examples/prebuilt) uses Rust on Debian 13 x86-64 and downloads a verified copy of `patchelf`. It relies on system glibc, GLib and GCC runtime libraries. No system GStreamer development kit is required. This example calls the C ABI directly. Full Rust bindings may also need development packages for GLib and other dependencies.

```sh
cd examples/prebuilt
anvix package :portable
ANVIX_OFFLINE=1 anvix package :portable
tar xzf dist/portable-x86_64-unknown-linux-gnu.tar.gz
GST_PLUGIN_SYSTEM_PATH_1_0="" ./bin/media
anvix inspect :staged --libs --json
```

```ts title="BUILD.ts"
import { workspace } from "anvix/cargo";
import { native } from "anvix/native";
import { app, archive } from "anvix/package";
import { host, target } from "anvix/platform";

// This relocation tool runs on the build host.
if (host.triple !== "x86_64-unknown-linux-gnu")
  throw Error("the Debian demo requires an x86_64 GNU/Linux host");
const tools = native.prebuilt({
  name: "elf-tools",
  version: "0.18.0-1.4",
  sources: {
    "x86_64-unknown-linux-gnu": {
      format: "deb",
      urls: ["https://deb.debian.org/debian/pool/main/p/patchelf/patchelf_0.18.0-1.4_amd64.deb"],
      sha256: "1d39a7973504a4a5eb4101293cca142b83055a5a0f94e1d4286ded2563289b92",
    },
  },
});
const patchelf = tools.file({ name: "patch", path: "usr/bin/patchelf" });
const version = "1.26.2-2";
const pool = "https://deb.debian.org/debian/pool/main/g/gstreamer1.0";
const lib = "lib/x86_64-linux-gnu";
const gst = native.prebuilt({
  name: "gst",
  version,
  sources: {
    "x86_64-unknown-linux-gnu": [
      {
        urls: [`${pool}/libgstreamer1.0-0_${version}_amd64.deb`],
        sha256: "08b463307fbde5496a346b1bb300b465cd22bd326f6f4634f482bf441af28a9b",
        format: "deb",
      },
      {
        urls: [`${pool}/libgstreamer1.0-dev_${version}_amd64.deb`],
        sha256: "40fbcf46c24fa453c96134bb868b1ad664c7815c0cb512cc0ba3c949371f1296",
        format: "deb",
      },
    ],
  },
  stripPrefix: "usr",
  relocatePrefix: "/usr",
  includes: ["include/gstreamer-1.0"],
  libraryDirs: [lib],
  pkgConfigDirs: [`${lib}/pkgconfig`],
  files: [`${lib}/libgstreamer-1.0.so`],
  runtime: {
    directory: lib,
    libraries: ["libgst*.so.*"],
    plugins: { [`${lib}/gstreamer-1.0`]: ["libgstcoreelements.so"] },
    licenses: ["share/doc/libgstreamer1.0-0/copyright"],
  },
});

workspace({ locked: true, native: { libraries: [gst.library] } });
const tree = app({
  name: "staged",
  binary: ":media",
  executable: "media",
  runtimeDeps: [gst],
  linux: {
    patchelf,
    libraries: {
      system: [
        "libgcc_s.so.*",
        "libc.so.*",
        "ld-linux*",
        "libgobject-*",
        "libglib-*",
        "libgmodule-*",
        "libm.so.*",
      ],
    },
  },
});
archive({ name: "portable", tree, format: "tar.gz" });
```

## Configure the SDK

- `sources` matches the full `target.triple` from `anvix/platform`, including architecture, OS and ABI. Pass `--target` for cross builds. A Cargo-only override does not change source selection. A missing target fails analysis. Two targets may share one universal package.
- Each source tries its `urls` as ordered mirrors. An array of sources merges every package, useful for separate runtime and development kits. Duplicate files and escaping links fail. `gst.downloads` exposes the original artifacts. `gst.sdk` points to a marker inside the SDK root. Select a file with `gst.file({name: "tool", path: "bin/tool"})`.
- Rust extracts ZIP, tar, tar.gz, tar.xz, tar.zst and deb. Only the deb data archive is read. Maintainer scripts never run. Layers merge before `stripPrefix` applies. Application changes reuse cached downloads and extraction.
- List SDK-relative static, shared or Windows import libraries in link order under `files`. To select a linkage explicitly, use `native.library({sdk: gst.sdk, linkage: "import", files: ["lib/foo.lib"]})`. Use `deps: [otherSdk]` for transitive compile, link and runtime requirements.
- Cargo accepts `native: {libraries: [gst.library]}` alongside an optional sysroot. Paths apply only to the task and its children, including `build.rs`. Declared directories populate `PKG_CONFIG_PATH`, `LIBRARY_PATH`, `C_INCLUDE_PATH` and `CPLUS_INCLUDE_PATH`, plus `LIB` and `INCLUDE` for Windows targets. In the selected .pc directories, `relocatePrefix` rewrites variable values starting with the specified prefix relative to `pcfiledir`.

## Vendor installers

For `pkg`, `msi`, `exe` and `custom`, supply an explicit extractor such as `extract: {tool: "msiextract", args: ["-C", "{dir}", "{archive}"]}`. The host tool must be on PATH or given by path. It receives the verified archive and creates the temporary output directory. Anvix passes arguments directly and never launches an installer automatically. Use trusted tools because they run with your permissions. Declare helper scripts in `extract.srcs` and select relative subtrees to merge with `extract.roots`.

The [cross-platform examples](https://github.com/SunDoge/anvix/blob/main/examples/prebuilt/rules/runtimes.ts) package the vendor gst-inspect tool from a Windows MSVC MSI with msiextract and a macOS Universal pkg with pkgutil. Compiling your own app also requires matching development packages. Different installer versions may require different extractors. The Windows sample assumes the VC runtime is installed.

## Runtime distribution

Pass `runtimeDeps` to `app()` and reuse the staged tree across archives and installers. `runtime.directory` selects the library search directory. `runtime.libraries` matches import filenames. Keep bundle patterns, `system` and `exclude` disjoint. Unclassified imports fail by default. Declare dynamically loaded modules with `runtime.plugins`. Every pattern must match. Plugins go under `lib/<folder>` on Linux, `PlugIns/<folder>` on macOS and `<folder>` on Windows. Their imports are scanned recursively. Configure the application's plugin search path separately. List license files in `runtime.licenses` to collect them by SDK.

The cache materializes file links as regular files. Direct app tree exports to tar, ZIP or deb on Unix restore same-directory library aliases. Directory links are unsupported. On macOS, `install_name_tool` rewrites imported paths and library IDs. Explicitly sign the resulting `macBundle` to sign nested libraries and plugins before the enclosing app. Verify loading, signing and license obligations on the target system before release.
