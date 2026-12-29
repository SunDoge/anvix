---
title: Application packaging
---

`anvix package` builds selected packages and exports each file with a matching `.sha256` checksum to `dist/`. Set `--out-dir` to change the directory. Repeated exports replace matching names and leave unrelated files intact. Use `anvix build :portable` for just the cache path. A bare `anvix build` skips package targets.

## Strip binary symbols

Use `strip` after linking and before signing or packaging. The rule writes a separate cached artifact with `-o`, preserving the original for debugging. The tool, mode and input participate in the cache key.

```ts title="BUILD.ts"
import { binary } from "anvix/cc";
import { strip } from "anvix/package";

const exe = binary({ name: "demo", srcs: ["main.c"], flags: ["-g"] });
strip({
  name: "portable",
  input: exe,
  out: "demo",
  provider: "gnu",
  mode: "debug",
  package: true,
});
```

```text title="BUILD.tyl"
import "anvix/cc";
import "anvix/core";
import "anvix/package";

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let exe = cc::binary(name: "demo", sources: ["main.c"], options: .{ flags: ["-g"] });
    let portable = package::strip(name: "portable", binary: exe.artifact, out: "demo", options: .{
        provider: .Gnu, mode: .Debug, package: true,
    });
    [exe.rule, portable.rule]
}
```

Run `anvix package :portable` to export `dist/demo` and its checksum. To include the result in an archive, omit `package: true` and pass the returned artifact to the archive rule.

Choose `gnu` (`strip`) or `llvm` (`llvm-strip`) explicitly. Use `tool` to select a compatible executable for the target, such as `aarch64-linux-gnu-strip` or `llvm-strip-19`. On macOS, select an installed LLVM tool. The system Apple strip uses different flags.

| TS / Tyle mode | Behavior |
| --- | --- |
| `debug` / `.Debug` | Remove debugging information |
| `unneeded` / `.Unneeded` | Also remove symbols unnecessary for relocation |
| `all` / `.All` | Apply the tool's `--strip-all` policy for the binary format |

Stripping can reduce diagnostic detail. Keep the original binary for symbolication. Select GUI components separately at compile time.

## Docker images

With Docker and Buildx installed, place your Dockerfile and its context in `image/` next to `BUILD.ts`. The first target loads the image into the local Docker store. The second runs `docker image save` after the build. Neither pushes to a registry.

```ts title="BUILD.ts"
import { docker } from "anvix/docker";

const image = docker.build({
  name: "image",
  context: "image",
  tag: "demo:local",
  buildArgs: { VERSION: "1.0" },
});
docker.save({ name: "image-tar", image, out: "demo.tar" });
```

```sh
anvix build :image
anvix package :image-tar --out-dir release --checksums sha256,blake3
docker load -i release/demo.tar
```

Each invocation runs Buildx so BuildKit can check the context and reuse layers. Use distinct tags for concurrent builds sharing a daemon. Both `context` (default `.`) and an explicit `dockerfile` path are relative to the package. By default Docker reads `Dockerfile` from the context. Exclude secrets, `.anvix/`, `.git/` and exported files with `.dockerignore`. Keep credentials out of `buildArgs`.

Use `target` to select a stage, `platform` for a Docker platform such as `linux/arm64`, and `builder` to select a Buildx builder. You can also set `labels`, `pull` and `noCache`. To export directly without loading a local tag, select a builder that supports the requested exporter. Some default Docker drivers reject direct tar exports.

```ts
docker.archive({
  name: "oci",
  context: "image",
  tag: "demo:local",
  builder: "my-builder",
  format: "oci", // "oci" | "docker"
  out: "demo.oci.tar",
});
```

To compose a Dockerfile in TypeScript, pass the artifact from `docker.file` to `docker.build`. Here `server` is an existing Anvix artifact whose output file is named `server`. The named context exposes its **entire parent directory**, including sibling files, to the builder.

```ts
const recipe = docker.file({
  name: "recipe",
  content: `FROM scratch
COPY --from=app /server /server
ENTRYPOINT ["/server"]
`,
});
docker.build({
  name: "server-image",
  context: "image",
  dockerfile: recipe,
  contexts: { app: { directoryOf: server } },
  tag: "server:local",
});
```

## Release checksums

The default is SHA-256 only. Pass `--checksums sha256,blake3` to export both `.sha256` and `.blake3`, or `--checksums blake3` for BLAKE3 alone. This works for built-in packages and custom rules with `package: true`. Changing the selection affects export only. Anvix writes the selected checksums even on build cache hits.

```sh
anvix package --checksums sha256,blake3 --out-dir release :portable
cd release
sha256sum -c ./*.sha256
b3sum -c ./*.blake3
```

Package and checksum filenames must be unique within an export. Use an empty release directory to avoid including leftover files from earlier exports.

## Export a custom installer

If a Python script already invokes dpkg-deb, NSIS or hdiutil, add `package: true` to its `genRule`. In this example the script takes a payload and target triple, chooses the packaging tool and writes the finished installer to `{out}`.

```ts title="packaging/BUILD.ts"
import { genRule } from "anvix/core";
import { target } from "anvix/platform";

const ext = target.os === "windows" ? "exe" : target.os === "macos" ? "dmg" : "deb";

genRule({
  name: "installer",
  package: true,
  tool: "python3",
  srcs: ["installer.py", "payload.zip"],
  args: ["{src:0}", "--input", "{src:1}", "--target", target.triple, "--out", "{out}"],
  out: `demo-${target.triple}.${ext}`,
});
```

```sh
anvix package //packaging:installer
anvix package --out-dir release //packaging:installer
anvix package
```

Anvix exports the single file declared by `out` byte for byte and generates a matching `.sha256` file. For example, the Linux x64 target produces `demo-x86_64-unknown-linux-gnu.deb` and `demo-x86_64-unknown-linux-gnu.deb.sha256`. All output and checksum filenames must be unique across rules and platforms in the same export.

To include this subpackage in a bare `anvix package` from the repository root, add `members: ["packaging"]` to the `workspace({ ... })` declaration in `WORKSPACE.ts`. A bare `anvix build` skips package targets. You can still build one explicitly with `anvix build //packaging:installer`. Omitting `package` or setting it to `false` keeps ordinary rule behavior regardless of the filename extension.

## Build a Windows NSIS installer on Linux

Install NSIS on the host and put `makensis` on PATH. Supply the Windows executable from CI at `ci/demo.exe`, an icon and an installer script. Choose either build file below. Packaging never runs the target executable.

```rust title="BUILD.tyl"
import "anvix/core";
import "anvix/package";

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let setup = package::nsis(name: "setup", out: "Demo Setup.exe", script: "installer.nsi", layout: .{ files: [
        .{path: "Demo App.exe", source: "ci/demo.exe"},
        .{path: "assets/icon.ico", source: "assets/icon.ico"},
    ] }, defines: [.{key: "TITLE", value: "Demo App"}]);
    [setup.rule]
}
```

```ts title="BUILD.ts"
import { nsis } from "anvix/package";

nsis({
  name: "setup",
  out: "Demo Setup.exe",
  script: "installer.nsi",
  files: { "Demo App.exe": "ci/demo.exe", "assets/icon.ico": "assets/icon.ico" },
  defines: { TITLE: "Demo App" },
});
```

```text title="installer.nsi"
Unicode true
Name "${TITLE}"
OutFile "${ANVIX_OUT}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Demo"
Icon "${ANVIX_ROOT}\assets\icon.ico"
Section
  SetOutPath "$INSTDIR"
  File "${ANVIX_ROOT}\Demo App.exe"
SectionEnd
```

```sh
anvix package :setup --target x86_64-pc-windows-msvc --checksums sha256,blake3
```

Anvix runs `makensis` in a temporary directory. `${ANVIX_ROOT}` points to the staged `files` and `tree` layout. Write the installer to `${ANVIX_OUT}`. Read the target architecture from `${ANVIX_ARCH}`. Pass extra macros through `defines` and reserve the `ANVIX_` prefix for Anvix. Declare the script, icons and project .nsh files as inputs. Include project headers with `!include "${ANVIX_ROOT}\common.nsh"`. Only build trusted scripts because the NSIS preprocessor can run host commands.

To reuse an `app` runtime directory, pass it as `tree` with `treePrefix: "app"` (`tree_prefix` in Tyle). Use `File /r "${ANVIX_ROOT}\app\*"` to include the executable and DLLs together. A ZIP can reuse the same tree. Windows ZIP targets, MSI and NSIS check for case collisions, reserved device names, invalid characters and trailing dots or spaces.

## One application, multiple platforms

Start with a project containing `main.go`, `go.mod` and `README.md`. Declare package destinations in `BUILD.ts`. You can also pass binary artifacts from other languages. Cross-compilation requires the corresponding [target toolchain](/en/cross/).

```ts
import { go } from "anvix/go";
import { archive, deb, dmg, macApp, msi } from "anvix/package";
import { host, target } from "anvix/platform";

const binary = go.binary({ name: "demo", srcs: ["main.go", "go.mod"] });
const version = "1.2.3";
const windows = target.os === "windows";
const files = { [windows ? "demo.exe" : "demo"]: binary, "README.md": "README.md" };

archive({ name: "portable", files, prefix: "demo" });

if (target.os === "linux") {
  deb({
    name: "installer",
    package: "demo",
    version,
    maintainer: "Example <dev@example.org>",
    description: "Demo application",
    files: { "usr/bin/demo": binary, "usr/share/doc/demo/README.md": "README.md" },
  });
} else if (windows) {
  msi({
    name: "installer",
    product: "Demo",
    manufacturer: "Example",
    upgradeCode: "ba17be3c-b118-4041-8c7f-64001ac9e12d",
    version,
    files,
  });
} else if (target.os === "macos") {
  const app = {
    product: "Demo",
    identifier: "org.example.demo",
    version,
    executable: "demo",
    files: { "MacOS/demo": binary, "Resources/README.md": "README.md" },
  };
  macApp({ ...app, name: "bundle" });
  if (host.os === "macos") dmg({ ...app, name: "installer" });
}
```

```sh
anvix package :portable --target x86_64-unknown-linux-gnu,aarch64-apple-darwin,x86_64-pc-windows-gnu
anvix package :bundle --target aarch64-apple-darwin
anvix package :installer --target x86_64-pc-windows-gnu
anvix package --out-dir .anvix/dist
```

Omit labels to export every package in the current configuration. Anvix builds triples sequentially and exports after all succeed. Default filenames include the label name, platform and extension. Include `target.triple` in custom `out` names to avoid collisions. Duplicate filenames fail the batch.

## Formats and host tools

- `archive` defaults to ZIP for Windows targets and tar.gz elsewhere. Both writers are built in. Set `format: "tar.xz"` to use the host's `xz`. Add a top-level directory with `prefix`.
- `deb` calls `dpkg-deb`. Paths are relative to the installation root. List Debian runtime dependencies in `depends`. The `DEBIAN/` directory is reserved.
- `msi` calls `wixl` for x86 or x64 and installs under Program Files for all users. Choose a unique UUID for your product's `upgradeCode` and keep it across releases. Use a three-part numeric version.
- `macApp` packages a macOS application in a ZIP. On a Mac, `dmg` uses `hdiutil` to create a compressed disk image with an Applications shortcut. Both take paths relative to `Contents/`, generate `Info.plist` and require an executable under `MacOS/`. See signing below. Notarization remains a separate step.

## Share a staged tree

Map local files or generated artifacts to destinations in `files`. One file may appear at multiple destinations. Use relative paths. Symlinks and escaping paths are rejected. To add generated assets or verify licenses, prepare a directory with a `genRule` whose main output is a marker such as `stage/.ready`. Both packages below reuse the same directory and exclude the marker.

```ts
archive({ name: "portable", tree: stage, prefix: "player", format: "tar.xz" });
deb({ ...metadata, name: "installer", tree: stage, treePrefix: "opt/player" });
```

## Bundle runtime libraries

Assume an executable target `player` and an SDK target `codecSdk` with a `lib/` directory beside its marker. Pass the result of `app()` as the `tree` of one or more packages.

```ts
import { app, archive } from "anvix/package";

const runtime = app({
  name: "runtime",
  binary: player,
  executable: "player",
  linux: {
    maxGlibc: "2.35",
    libraries: {
      bundle: {
        codec: { sdk: codecSdk, patterns: ["libcodec.so.*"], required: true },
      },
      system: ["libc.so.*", "libm.so.*", "libgcc_s.so.*"],
      exclude: ["libvulkan.so.*"],
    },
  },
});
archive({ name: "portable", tree: runtime });
```

Anvix matches import basenames against globs and recursively copies libraries matched by `bundle`. Each group can set `directory` relative to its SDK marker. Use `"."` for siblings. Defaults are `lib` on Unix and `bin` on Windows. With `required: true`, every pattern must match. Mark OS dependencies as `system` and libraries forbidden in the bundle as `exclude`. Neither is copied or traversed. Overlapping categories or SDKs fail. Unknown imports fail by default. Use `strict: false` during adoption to report and skip them.

- `linux` uses `patchelf` to set the search path to `$ORIGIN/../lib` for the executable in `bin/` and `$ORIGIN` for libraries.
- `macos` supports thin and 64-bit universal Mach-O. It uses `install_name_tool` to reference dylibs in `Frameworks/` from `MacOS/`. Pass a `patchelf` or `installNameTool` target in the respective platform block to override PATH lookup.
- `windows` matches DLLs case-insensitively and places them beside the EXE.

`anvix inspect :player --libs --json` builds the unique associated app in the same package and prints the packaged `libraries.json` manifest, including sources and importers. Select `:runtime` explicitly when several policies exist. Without a policy, inspection lists direct imports only. Use [runtime.plugins](/en/prebuilt/) to include dynamically loaded plugins and scan their imports. Entries in `files` are copied without scanning. Test the result on the target OS before release.

### Check the Linux glibc baseline

`linux.maxGlibc` checks the executable and every shared library staged by `app()` for strong ELF version requirements. It ignores weak requirements. A violation names the file, required version and configured limit. Reuse `linux.glibc` from the [Zig toolchain](/en/cross/) or set a limit independently. This check never changes the compiler.

The check excludes system libraries and extra files added later, such as plugins. Verify C++ ABI compatibility and distribution package dependencies separately. Test on the oldest supported system.

## Signing artifacts

Import `sign` and choose a signer explicitly. Keys stay in the host GPG keyring, macOS Keychain or Windows certificate store. Use public identifiers in build files. Never put secrets in the configuration, including timestamp URLs. The signing tool must be on the host PATH.

For a detached GPG signature, replace the example fingerprint and run `anvix package :portable :signature` to export both files. Use `.sig` for binary signatures and `.asc` with `armor: true`.

```ts
import { archive } from "anvix/package";
import { gpg, sign } from "anvix/signing";

const input = archive({ name: "portable", format: "zip", out: "demo.zip", files: { demo: "demo" } });
sign({
  name: "signature",
  input,
  out: "demo.zip.asc",
  signer: gpg({ fingerprint: "0123456789ABCDEF0123456789ABCDEF01234567", armor: true }),
});
```

On macOS, stage a bundle and sign it once. Run `anvix package :portable :installer` to reuse it for both formats. Sign nested code before adding it to the bundle. The optional `entitlements` field accepts a plist source or artifact.

```ts
import { archive, dmg, macBundle } from "anvix/package";
import { codesign, sign } from "anvix/signing";

const bundle = macBundle({
  name: "bundle",
  product: "Demo",
  version: "1.2.3",
  identifier: "org.example.demo",
  executable: "demo",
  files: { "MacOS/demo": "demo" },
});
const signed = sign({
  name: "signed",
  input: bundle,
  signer: codesign({
    identity: "Developer ID Application: Example (TEAMID)",
    hardenedRuntime: true,
    timestamp: true,
  }),
});
archive({ name: "portable", format: "zip", tree: signed });
dmg({ name: "installer", bundle: signed });
```

On Windows, pass an EXE or MSI to `sign`. Replace the thumbprint with the certificate's SHA-1 identifier. SignTool uses SHA-256 for the file digest and optional RFC 3161 timestamp (`timestampUrl`).

```ts
import { sign, signtool } from "anvix/signing";

sign({
  name: "signed",
  input: "demo.exe",
  out: "demo-signed.exe",
  signer: signtool({ thumbprint: "0123456789ABCDEF0123456789ABCDEF01234567" }),
});
```

Signing runs on each build of the selected target and verifies the result before export. File signing works on copies. Signing actions bypass shared caches and keep local outputs under `.anvix/signed` until `anvix clean`. Subsequent packaging rules follow normal cache settings.

## macOS background services

Use `anvix/launchd` to generate standalone plists. Choose `daemon()` for a system service or `agent()` for a logged-in user. This example assumes a local executable named `demo` and a provisioned user named `demo` on the destination. Executable paths refer to the destination machine.

```ts
import { agent, daemon } from "anvix/launchd";
import { archive } from "anvix/package";

const worker = daemon({
  name: "worker",
  label: "org.example.worker",
  user: "demo",
  executable: "/usr/local/bin/demo",
  args: ["worker", "--port", "9000"],
  keepAlive: true,
  package: true,
});

const login = agent({
  name: "login",
  label: "org.example.login",
  executable: "/usr/local/bin/demo",
  args: ["login"],
  runAtLoad: true,
});

archive({
  name: "mac-services",
  files: {
    "usr/local/bin/demo": "demo",
    [`Library/${worker.directory}/${worker.plist}`]: worker,
    [`Library/${login.directory}/${login.plist}`]: login,
  },
});
```

```sh
anvix package :worker :mac-services
plutil -lint dist/org.example.worker.plist
```

Set `package: true` to export a plist separately. Install and register the archived jobs during deployment. Generating a plist never runs launchctl. For Linux see [systemd services](/en/systemd/).

## Native Windows services in MSI packages

For executables that implement the Windows Service Control Manager (SCM) protocol, `native()` returns configuration for `msi({ services: [...] })`. Each service must reference a distinct installation path in `files`. Use a version of `wixl` with service table support.

```ts
import { native, service } from "anvix/windows";
import { msi } from "anvix/package";

const monitor = service({
  name: "DemoMonitor",
  displayName: "Demo Monitor",
  provider: native(),
  executable: "bin/monitor.exe",
  account: "LocalService",
  start: "automatic",
  startOnInstall: true,
});

msi({
  name: "setup",
  product: "Demo",
  version: "1.0.0",
  manufacturer: "Example",
  upgradeCode: "ba17be3c-b118-4041-8c7f-64001ac9e12d",
  files: { "bin/monitor.exe": "monitor.exe" },
  services: [monitor],
});
```

```sh
anvix package --target x86_64-pc-windows-gnu :setup
```

The `start` setting controls startup policy. Set `startOnInstall: true` to start the service during installation. The installer stops existing services during installation and removal and unregisters them on removal. Choose `LocalService`, `NetworkService` or `LocalSystem`. Generate a unique upgradeCode for your product and retain it across upgrades.

## Wrap an ordinary Windows executable with WinSW

`winsw()` generates XML. Supply the WinSW executable and application in your project and bundle them in the same ZIP. WinSW resolves `%BASE%` to the wrapper directory.

```ts
import { service, winsw } from "anvix/windows";
import { archive } from "anvix/package";

const config = service({
  name: "DemoRunner",
  provider: winsw(),
  executable: "%BASE%\\demo.exe",
  args: ["serve", "--port", "9000"],
  account: "LocalService",
  start: "automatic",
  restartOnFailure: true,
  package: true,
});

archive({
  name: "windows-service",
  format: "zip",
  files: {
    [config.wrapper]: "WinSW.exe",
    [config.xml]: config,
    "demo.exe": "demo.exe",
  },
});
```

`anvix package :DemoRunner` exports only the XML and checksum. Use `anvix package :windows-service` for the ZIP. After extraction, run `DemoRunner.exe install` and `DemoRunner.exe start` on the destination. The build never runs these commands.

## Delta releases

```sh
anvix package :portable --delta-from previous/demo --delta-algorithm bsdiff --checksums sha256,blake3
anvix delta previous/app current/app --algorithm zstd --output update.avdelta
```

The first command requires exactly one package output. For an output named `demo` it exports the full file, `demo.bsdiff.avdelta` and checksums for both. Supply both delta flags together. Generation happens at export time so you can change the base on a cache hit. Keep the exact previous package bytes on the client. Compressed installers may yield little bandwidth savings.

The second command compares two files or two directories and requires a fresh output path. Directory mode reuses unchanged and renamed files by BLAKE3 and computes deltas for same-path changes. Both commands require an explicit `bsdiff` or `zstd` choice. Bsdiff usually yields smaller patches, while Zstd builds faster. Each changed file uses a complete compressed frame if that is smaller.

Depend on `crates/anvix-delta` with default features. Authenticate the patch against trusted signed metadata before staging it in a private directory.

```rust
anvix_delta::apply("previous/app", "update.avdelta", "staged/app")?;
```

The parent must exist and the destination must be new. The client checks the base, patch and restored contents. The application handles downloads, signature verification, activation and full-download fallback. Limits are 256 MiB per file, 100,000 files and 8 GiB per tree. Directory mode accepts regular files with portable UTF-8 paths, skips empty directories and rejects symlinks. For apps requiring symlinks, compare the packaged files.

## Signed update manifests

Package one platform at a time. Set `ANVIX_UPDATE_KEY_FILE` in trusted release jobs to the path of an unencrypted Ed25519 PKCS#8 PEM private key. Mount it outside the checkout and output directory. Embed the corresponding SPKI PEM public key in the application. Keep private key contents out of build scripts and command arguments.

```sh
anvix package :portable --update-app plicowarden --update-platform windows-x86_64 \
  --update-version 0.1.6 --delta-from previous/plicowarden.zip \
  --delta-from-version 0.1.5 --delta-algorithm bsdiff
```

The three `--update-*` options enable signing together and require one full package. Omit all three `--delta-*` options for a full-only release. The publisher explicitly supplies the platform ID independently of cross-compilation flags. Publish `update-windows-x86_64.json` and `update-windows-x86_64.json.sig` alongside the assets. The latter is a 64-byte Ed25519 signature over the exact JSON bytes. Preserve those bytes during upload. Checksum sidecars still follow `--checksums`. Every manifest includes SHA-256.

Use the default features of `crates/anvix-update` on the client. Call `anvix_update::verify` with the embedded public key, original JSON, signature, expected app ID, platform and trusted version floor. The returned manifest's `select` chooses a smaller delta only for a matching base version and SHA-256. Check downloads from every mirror with `Artifact::verify` and reconstructed packages with `release.full.verify`. Reject unauthenticated manifests. On delta failure, download and verify the full package from the same authenticated manifest. This single-key scheme does not implement expiry checks, threshold signatures or key rotation.
