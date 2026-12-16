---
title: Application packaging
---

`anvix package` builds selected packages and exports each file with a matching `.sha256` checksum to `dist/`. Set `--out-dir` to change the directory. Repeated exports replace matching names and leave unrelated files intact. Use `anvix build :portable` for just the cache path. A bare `anvix build` skips package targets.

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
- `macos` supports single-architecture Mach-O. It uses `install_name_tool` to reference dylibs in `Frameworks/` from `MacOS/`. Pass a `patchelf` or `installNameTool` target in the respective platform block to override PATH lookup.
- `windows` matches DLLs case-insensitively and places them beside the EXE.

`anvix inspect :player --libs --json` builds the unique associated app in the same package and prints the packaged `libraries.json` manifest, including sources and importers. Select `:runtime` explicitly when several policies exist. Without a policy, inspection lists direct imports only. Add dynamically loaded plugins such as those opened by `dlopen` explicitly via `files`. Test the result on the target OS before release.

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
