---
title: External sources and patches
---

Declare sources in the root `WORKSPACE.ts` and reference them by name in any package's `BUILD.ts`. You can switch between Git and HTTP archives if the name and extracted layout stay the same.

## Pin a Git commit

```ts
import { workspace } from "anvix/workspace";
import { git } from "anvix/git";

workspace({ name: "demo" });
git.repository({
  name: "hello",
  url: "https://github.com/octocat/Hello-World.git",
  commit: "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d",
});
```

Anvix uses system Git to shallow-fetch a full 40-character SHA-1 commit ID. The server must support fetching by commit. For private repositories, use an address such as `ssh://git@host/team/repo.git` and configure SSH or a Git credential helper first. Keep credentials out of URLs.

## Migrate from Git submodules

Suppose your project keeps a codec library in `third_party/codec`. Check the recorded commit and remote first.

```sh
git ls-tree HEAD -- third_party/codec
git config -f .gitmodules --get-regexp '^submodule\..*\.url$'
```

1. Copy the full ID from the first command's `160000 commit` line into `commit` in `git.repository`. Name the source `codec`. Convert relative paths or `git@host:team/repo.git` to an absolute URL such as `ssh://git@host/team/repo.git`.
2. Run `anvix fetch codec`. Replace paths to `third_party/codec` with [source references](#reference-sources-in-buildts). If you trust the upstream build rules, you can also [reference their targets](#use-upstream-targets).
3. Build and test in a fresh checkout with submodules uninitialized. Check CI, packaging scripts and editor settings for old paths. Save uncommitted work in the submodule before removing it.

Use a [local override](#local-overrides) to develop in a separate checkout and [export patches](#maintain-patches) when ready.

## Track a branch or tag

Choose one of `commit`, `branch` or `tag`. Your team can track an internal branch in `WORKSPACE.ts` while building the same commit.

```ts
import { workspace } from "anvix/workspace";
import { git } from "anvix/git";

workspace({ name: "player" });
git.repository({
  name: "codec",
  url: "ssh://git@example.com/team/codec.git",
  branch: "main",
  buildFile: true,
});
```

On first use, Anvix resolves the branch or tag (including annotated tags), exports the source, verifies patches and records the URL, full Git ref and commit ID under `sources` in `anvix.lock`. Commit both files. Subsequent builds use the locked commit. Explicit `commit` pins need no lock entry.

```sh
anvix fetch codec
anvix update codec
anvix update
ANVIX_LOCKED=1 anvix build
```

`update codec` updates one source. `update` refreshes all branches and tags and removes unused source locks. Anvix writes the lockfile once all selected sources pass fetching and patch verification. Remove their local overrides first. In CI, `ANVIX_LOCKED=1` prevents lockfile changes and local overrides. Set `ANVIX_OFFLINE=1` separately for offline builds.

### Checkout options and caching

- Regular Git fetches share bare repository objects by URL. Each workspace exports its own tree. Set `ANVIX_GIT_CACHE` to override `$XDG_CACHE_HOME/anvix/git` or `~/.cache/anvix/git`. Restrict private caches to trusted users.
- `sparse: ["src", "include"]` uses Git cone mode, including immediate files in ancestor directories. Anvix requests blobs on demand and shares partial Git objects by URL across workspaces and sparse selections. A new workspace can export cached paths offline; missing objects require an online fetch. Transfer size depends on server filtering. Sparse checkouts exclude recursive submodules.
- Enable `submodules: "recursive"` explicitly for trusted repositories only. LFS files in the main repository stay as pointers unless `lfs: true` enables system `git-lfs`. Prepare submodules and LFS online in each workspace first.
- Symlinks are rejected by default. `symlinks: "copy"` expands relative internal links to ordinary files or directories and rejects absolute paths, escapes and cycles. Exports omit Git metadata.

## Local overrides

```sh
anvix override codec ../codec
anvix override
anvix build
anvix override --remove codec
```

Mappings live in `.anvix/overrides.json` and leave `WORKSPACE.ts` and locks intact. The next build snapshots the local directory, skipping upstream fetches and patches. Git checkouts include tracked and unignored new files. Plain directories skip `.git`, `.anvix`, `target`, `node_modules` and `.venv`. Overrides exclude symlinks and nested submodules. Rebuild manually after external edits because `watch` only monitors the workspace. Removing an override restores the locked version on the next build or `fetch`.

## Edit and push a Git dependency

Use `repo edit` to work on a dependency in an independent checkout. Add `/repos/tyle/` to the parent project's `.gitignore`. In `WORKSPACE.ts`, set `url` for reads and an optional `pushUrl` for writes. Both default to the same endpoint when you omit `pushUrl`.

```ts
import { git } from "anvix/git";

git.repository({
  name: "tyle",
  url: "https://github.com/SunDoge/tyle.git",
  pushUrl: "ssh://git@github.com/SunDoge/tyle.git",
  branch: "main",
});
```

```sh
anvix repo edit tyle
anvix repo status tyle
git -C repos/tyle remote -v
```

The first edit checks out the locked commit, resolving a missing branch or tag pin once. Subsequent edits reuse the checkout. To start a new checkout on a feature branch, use `anvix repo edit tyle --branch fix-parser`. In an existing checkout use `git -C repos/tyle switch -c fix-parser`.

Edit and commit inside `repos/tyle`. With a clean working tree, `anvix repo push tyle` pushes only the current branch to the same branch name on the push remote. It never forces or changes the lock. Configure Git SSH access first. After merging upstream, switch back to the declared branch and run `anvix repo update tyle` to fast-forward and refresh `anvix.lock`. Update rejects local-only commits, tags and fixed revisions.

Editing enables a local override. Keep the [Cargo path dependency](/en/cargo/) under `.anvix/external/by-name/tyle/crates/tyle` and declare `externalSources: ["tyle"]`. Anvix builds refresh the snapshot. Run `anvix fetch tyle` before invoking Cargo directly after changes. To restore the pin, run `anvix override --remove tyle` then `anvix fetch tyle`. The Git checkout stays intact.

Use a full Git source without patches, sparse selection, submodules, symlinks or LFS. The first edit needs network access for remote repositories. Locked mode permits status only.

### Batch local commits

Commit changes inside each checkout first. Use `repo pin` for all active checkouts or name one. Each must be clean and on its declared branch. Pinning writes the local HEAD to `anvix.lock` without creating a bundle. Status compares against cached origin branches. Use `--fetch` to refresh them.

```sh
anvix repo status tyle --fetch
anvix repo pin tyle --cargo-package tyle
git add anvix.lock Cargo.lock
git commit -m "build: pin local Tyle changes"
anvix repo publish --dry-run
```

For an existing Cargo Git dependency, pass one repository name and `--cargo-package` with its package name. Anvix runs Cargo update with a process-local Git URL mapping. Cargo keeps the original URL in `Cargo.lock` and may refresh the registry index. Review both lockfiles. Other machines need the unpublished commits in their local caches or checkouts until publication.

Repeat for each batch. The dry run uses only local Git data. With clean worktrees and committed locks, `anvix repo publish` checks the origin destinations, pushes active repositories in dependency order, then pushes the workspace branch. Edges come from committed `anvix.lock` files, including intermediate local revisions. Declare those Git URLs in the root workspace. Anvix checks that pinned commits can be fetched from their read URLs before pushing each consumer. A failure stops later pushes. Earlier pushes remain visible. Resolve the problem and retry. Ordinary Git pushes bypass these checks.

### Optional offline handoff

To share unpublished commits using bundles, save them before advancing the locked base with `repo pin`.

Commit your edits inside each checkout first. Save all active checkouts together, or pass a source name to save just that checkout. Saving and restoring never push or create Git commits.

```sh
anvix repo status
anvix repo save
git add repo-lock/ WORKSPACE.ts anvix.lock
git diff --cached --stat
```

Include the manifest and referenced bundles in the parent commit. In another checkout run `anvix repo restore` to fetch each base, verify the BLAKE3 digest, import the missing Git objects and activate the local override. The original commit IDs are preserved. Each bundle contains history since the locked base, including any private files committed along the way. Review it before sharing. Keep the base reachable upstream. A revision equal to the base needs no bundle.

Restore requires a clean, matching branch that can fast-forward. It processes repositories one at a time. If one fails, earlier restores remain active. Resolve the conflict and retry. Saving again retains existing files in `repo-lock/`. Only the bundles referenced in `manifest.json` are needed for the current state.

## Download a single file

Use `http.file` in `BUILD.ts` for the original bytes. Its return value is an `Artifact`. Pass it to another rule or run `anvix build :runtime` to obtain its path.

```ts title="BUILD.ts"
import { http } from "anvix/http";

const raw = http.file({
  name: "runtime",
  out: "runtime.deb",
  urls: ["https://deb.debian.org/debian/pool/main/g/gstreamer1.0/libgstreamer1.0-0_1.26.2-2_amd64.deb"],
  sha256: "08b463307fbde5496a346b1bb300b465cd22bd326f6f4634f482bf441af28a9b",
});
```

Supply the same checksum and ordered mirrors as for `http.archive`. The download runs on demand. Cached downloads are verified on reuse. Set `ANVIX_OFFLINE=1` to disallow network downloads. For an extracted SDK, see [prebuilt native dependencies](/en/prebuilt/).

## Use HTTP archives

Replace the Git declaration with an archive of the same version. Checksums cover raw downloads and may change after repacking. Pin release assets and keep mirrors for production builds.

```ts
import { workspace } from "anvix/workspace";
import { http } from "anvix/http";

workspace({ name: "demo" });
const commit = "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d";
http.archive({
  name: "hello",
  urls: [`https://codeload.github.com/octocat/Hello-World/tar.gz/${commit}`],
  format: "tar.gz",
  sha256: "39a4b97b9d108782fa7466b07160a2c9227a7da07725ad4110c41be6014e4160",
  stripPrefix: `Hello-World-${commit}`,
});
```

- Anvix tries `urls` in order, moving on after download or checksum failures.
- Supply one of `sha256`, `blake3` (hexadecimal) or `integrity` (`sha384-` followed by Base64).
- Supported formats include ZIP, tar, tar.gz, tar.xz, tar.zst and deb. Set `format` if the first URL lacks a usable extension. `stripPrefix` keeps only the specified directory's contents.
- Unpatched HTTP sources work without Git.

## Reference sources in BUILD.ts

```ts
import { genRule } from "anvix/core";
import { external } from "anvix/external";

const hello = external("hello");
genRule({
  name: "readme",
  srcs: [hello.path("README")],
  tool: "cp",
  args: ["{src:0}", "{out}"],
  out: "README",
});
```

`anvix build :readme` prepares the selected target's sources automatically. Paths are relative to the source root. Use `{src:0}` for the first input in command arguments. C/C++ rules also accept references in headers and include directories.

```ts
import { library as ccLibrary } from "anvix/cc";
import { external } from "anvix/external";

const codec = external("codec");
ccLibrary({
  name: "codec",
  srcs: codec.glob(["src/**/*.c"], ["src/**/*_test.c"]),
  hdrs: codec.glob(["include/**/*.h"]),
  publicIncludes: [codec.path("include"), codec.root],
});
```

`path()` and `root` just create references. `glob()` reads the patched file list and prepares sources immediately, even during `check`, `query` or `plan`. External `BUILD.ts` files are disabled by default.

[Cargo path dependencies](/en/cargo/) can reference sources via `externalSources`. `anvix fetch` prepares a stable copy at `.anvix/external/by-name/<name>` and prints the original snapshot path.

## Use upstream targets

Set `buildFile: true` only for trusted build scripts. This enables root and nested packages in Git or HTTP sources. Suppose `lib/BUILD.ts` exports a public static library named `codec`.

```ts
import { binary as ccBinary } from "anvix/cc";
import { external } from "anvix/external";

const codec = external("codec");
ccBinary({
  name: "player",
  srcs: ["main.cpp"],
  deps: [codec.target("//lib:codec")],
});
```

Use `codec.target(":codec")` for a root target. Anvix prepares packages on demand and checks TypeScript types and visibility. Upstream `//lib:codec` resolves from the external source root. Declare toolchains and other sources in the main project because upstream `WORKSPACE.ts` files are not merged automatically. Even `check` and `query` may fetch sources when loading targets.

## Maintain patches

Check out the locked commit separately, edit files and stage them with `git add`. Run the following in the main workspace.

```sh
anvix patch codec ../codec --output patches/codec.patch
```

Add `patches: ["patches/codec.patch"]` to the declaration and commit the patch. Use `--refresh` to rewrite a declared patch after further edits.

```sh
anvix patch codec ../codec --output patches/codec.patch --refresh
```

For stacked patches, stage all changes from the locked commit through the current layer. Anvix applies earlier layers in a temporary Git index, exports only the current difference and verifies the entire stack. New patches go last by default. Write to a `.patch` or `.diff` inside the workspace. HTTP sources also accept manually generated patches.

Anvix runs system `git apply --no-index -p1` in array order in a temporary directory. On failure it reports the filename and discards the incomplete snapshot.

```sh
anvix fetch codec                 # Verify one source and print its local path
anvix fetch                       # Prefetch all external sources
ANVIX_OFFLINE=1 anvix build :player
```

Changing patch content or order creates a new snapshot. Downloaded upstream sources can be reused offline. Avoid editing `.anvix/external` directly. `anvix clean` removes exported snapshots but keeps upstream Git caches and verified archives.
