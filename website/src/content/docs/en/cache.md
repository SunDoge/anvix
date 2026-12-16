---
title: Tool versions and caching
---

- Anvix uses a [pinned nightly](https://github.com/SunDoge/anvix/blob/main/rust-toolchain.toml) and DICE uses the Buck2 revision pinned in [Cargo.toml](https://github.com/SunDoge/anvix/blob/main/crates/anvix/Cargo.toml). Commit Cargo.lock to reproduce Rust dependencies and tsrs in CI.
- External tools prefer [declared toolchains](/en/toolchains/) and fall back to PATH. Standardize compilers, .NET and FFmpeg with a tool manager or pinned CI image. Cache keys include tool file digests. Versions behind launchers, SDKs, dynamic libraries, drivers and environment changes may escape detection. Change `ANVIX_CACHE_SALT` or stop builds and clear `.anvix/cache` when switching environments.
- Action keys include content digests and Unix permission bits for declared sources and headers. Changing only the executable bit can invalidate an action. Before storing a new result, `genRule` rechecks declared local sources. If they changed during execution, retry the build after edits finish. The new key format repopulates affected caches on the first build after upgrading. External commands still have access to the environment and filesystem. Declare all inputs explicitly.
- DICE tracks inputs and results per label, reuses shared dependencies and computes independent targets concurrently. `watch` uses notify to coalesce Linux file events, ignoring .git, .anvix, target and node_modules. Restart after manual cache edits or tool changes.
- The Linux daemon keeps the last successful build’s inputs and root products. For the same ordered targets it rechecks inputs and generated outputs, then follows reverse dependencies to schedule affected roots. Dynamic actions such as Cargo still run their own checks. The execution phase in `anvix trace json` reports how many roots were reused.
- File digests and action keys use BLAKE3. SQLite under `.anvix` stores device, inode, length and nanosecond mtime and ctime. Reuse requires matching metadata and timestamps older than the current build. The daemon checks a sharded quick_cache of about 16,384 fingerprints, then SQLite, then rehashes. Inspect hits via `ANVIX_STATS=1`, `anvix trace show` or the memory and sqlite fields in `anvix.fingerprint_hits`. For targets with at least 512 sources, the daemon checks metadata in parallel, updates changed digests and retains up to 16 batches. Traces count batch hits separately. With unreliable timestamps or notifications, force disk rehashing via `ANVIX_REHASH=1`.
- Anvix uses Postcard for local and shared action manifests, compiled TypeScript modules, shell completions, Cargo dep-info records and daemon messages. The new action keys invalidate previous results. The first build repopulates the cache automatically. CLI JSON output and trace exports retain their formats.
- `.anvix/cache/blake3-v1` stores outputs alongside `.postcard` manifests. The Linux daemon keeps a bounded cache of verified trees. It checks metadata for the manifest, every directory and every file before reusing a tree. Any change triggers a full scan and manifest verification. Set `ANVIX_REHASH=1` to bypass metadata reuse. Anvix verifies missing files against their BLAKE3 digests and restores their permissions. If an artifact cannot be restored, Anvix tries the next cache level or executes the action.
- Declare every file input and generate deterministic outputs. Use trusted projects only. Tools can execute arbitrary commands. Anvix currently provides neither OS sandboxing nor remote execution.

## Sharing across Git worktrees

Anvix automatically shares build artifacts between worktrees of the same Git repository on the same machine. Run the same build in a new worktree. A `RESTORE` event indicates a local restore. Use `anvix explain //:target` to see whether it came from the global cache.

- On Linux the default is `$XDG_CACHE_HOME/anvix/build-v1` or `~/.cache/anvix/build-v1`. Set `ANVIX_CACHE_DIR` to an absolute directory outside your checkouts to move the store. Anvix creates a `build-v1` subdirectory.
- The content store deduplicates identical bytes across repositories. Action results are isolated by Git common directory, workspace subdirectory, host platform and cache salt. Separate clones can opt into the same scope with `ANVIX_CACHE_NAMESPACE=my-team/project`. Use a unique namespace for each trusted project.
- Standalone directories use `.anvix/cas/blake3` unless a namespace or explicit cache directory is set. Standalone builds using the same explicit directory share one default namespace. Set `ANVIX_CACHE_DIR=off` to disable the global layer. Remote cache settings are independent.
- Concurrent builds lock individual action keys. Each worktree receives private copies or copy-on-write clones. `anvix clean` clears local outputs and fingerprints, leaving the global store and other worktrees intact.
- When output bytes contain the workspace's absolute path, Anvix keeps a private reference for garbage collection and skips cross-worktree reuse. This check cannot detect every encoded path or undeclared input. Only share trusted, reproducible builds. The global store can contain private files. Cargo target directories, daemon state, traces and SQLite fingerprints remain local.

## Global cache maintenance

Run these commands from any directory. They cover **all repositories** in the selected global store.

```sh
anvix cache stats
anvix cache gc --dry-run
anvix cache gc --max-age 14d --max-size 20GiB --dry-run
anvix cache gc --max-age 14d --max-size 20GiB
```

Both commands accept `--json`. Statistics count the logical bytes of manifests, unique blobs and verified archive downloads. Unreferenced blobs are a subset of the blob total. Filesystem compression, reflinks and local copies can make actual disk savings differ.

Manual collection removes invalid manifests and unreferenced blobs. With no limits, it also evicts actions and downloads unused for 30 days. `--max-age` accepts durations like `12h` or `7d`. `--max-size` alone applies only a size limit. When combined, age runs first, followed by least recently used entries until the store fits. A shared blob stays until its last reference is gone. Last-use times update at most once per hour.

Builds attempt automatic collection at most once per day, with a 30-day retention period including unreferenced blobs. Set `ANVIX_CACHE_AUTO_GC=0` to disable it, for example before working offline with pinned downloads. Manual GC reports a busy cache during an active build. Automatic collection defers until the store is idle. Neither touches workspace outputs, Git mirrors or remote storage.

## Shared cache

Anvix checks the workspace and global store before consulting an explicitly configured remote backend. This example enables remote writes for one build.

```sh
export ANVIX_CACHE_URL="file://$HOME/.cache/anvix/my-project"
ANVIX_CACHE_WRITE=1 anvix build //website:build
```

| Backend             | Example ANVIX_CACHE_URL                | Behavior                                    |
| ------------------- | -------------------------------------- | ------------------------------------------- |
| Shared directory    | `file:///var/cache/anvix/my-project`   | Direct reads and atomic writes              |
| Bazel REAPI         | `grpcs://cache.example.org/my-project` | gRPC ActionCache and ByteStream             |
| HTTP object store   | `https://cache.example.org/my-project` | OpenDAL reads, writes require PUT support   |
| S3 or Cloudflare R2 | `s3://build-cache/my-project`          | Native OpenDAL access to an existing bucket |

By default, remote sharing covers cacheable JS workspace tasks only. `ANVIX_CACHE_GENRULES=1` also shares entire genRule action directories, including unpublished byproducts. Enable it only for portable rules with complete inputs and outputs free of secrets and absolute workspace paths. Cargo compilation, C++ compilation and arbitrary test processes never upload automatically. Separate projects, tool environments and trust boundaries by prefix. Change `ANVIX_CACHE_SALT` when tools change.

On a local miss with directory, HTTP or S3 backends, Anvix reads `ac/<key>`, reuses local CAS files and downloads missing `cas/<blake3>` or `cas/zstd/<blake3>` objects. It verifies paths, permissions and digests before use. Failed or corrupt downloads trigger local execution. With `ANVIX_CACHE_WRITE=1`, new actions upload files before publishing manifests. Failed uploads produce warnings. Inspect shared hits with `anvix trace`.

Read only from storage controlled by trusted writers. Digests cannot authenticate publishers. Keep write credentials away from untrusted PRs.

### Remote compression

HTTP, S3 and Zstd-capable REAPI services default to mzstd level 3. Configure backend and level in `WORKSPACE.ts`.

```ts
import { workspace, cache } from "anvix/workspace";
import { s3 } from "anvix/cache/s3";
import { zstd } from "anvix/compression/zstd";

workspace({ name: "demo" });
cache({
  remote: s3({
    bucket: "anvix-cache",
    prefix: "demo",
    compression: zstd({ level: 3 }),
  }),
});
```

Alternatively import `http` from `anvix/cache/http` or `reapi` from `anvix/cache/reapi`. Both accept `url` and optional `compression`. Levels range from 1 to 9. Try 1 on fast LANs. `compression: false` disables compressed uploads while keeping compressed HTTP and S3 objects readable.

`ANVIX_CACHE_URL` and `ANVIX_CACHE_ZSTD_LEVEL` override the address and level. Level 0 disables compression. Writes require `ANVIX_CACHE_WRITE=1`. When `ANVIX_JS_CACHE_URL` is set separately, JS tasks use `ANVIX_JS_CACHE_ZSTD_LEVEL` and `ANVIX_JS_CACHE_WRITE`.

Uploads skip compression for files below 4 KiB and recognizable formats such as gzip, ZIP and PNG. Anvix stages compressed files individually under `.anvix` and uploads compressed bytes only when smaller. Local CAS and `file://` retain raw bytes. Digests always cover original content. New clients read old manifests. Disable compressed uploads for mixed deployments because older clients cannot read HTTP or S3 manifests containing compressed objects.

REAPI negotiates Zstd via `GetCapabilities` and uses ByteStream `compressed-blobs/zstd` when available. Unsupported or failed compressed transfers fall back to `blobs`.

### Bazel remote cache

For REAPI v2 services, specify a gRPC endpoint and optional instance name. Try this with bazel-remote running locally.

```sh
export ANVIX_CACHE_URL=grpc://127.0.0.1:9092/my-project
ANVIX_CACHE_WRITE=1 anvix build //website:build
```

`grpc://` uses plaintext. `grpcs://` uses TLS with system trust roots. Anvix streams SHA-256 addressed files via ByteStream and reads and writes ActionResult via ActionCache. The stdout field carries the Anvix manifest. Downloads also undergo BLAKE3 verification. Anvix-specific action keys allow sharing infrastructure and identical files while keeping Bazel action results separate. Only cache reads and writes are supported. Remote execution and credential configuration remain unavailable.

### S3 and Cloudflare R2

Set `AWS_ACCESS_KEY_ID` and `AWS_SECRET_ACCESS_KEY` in the environment. Add `AWS_SESSION_TOKEN` for temporary credentials. Keep secrets out of URLs and build scripts.

```sh
# AWS S3, substitute your bucket, project and region
export ANVIX_CACHE_URL=s3://build-cache/my-project
export AWS_REGION=us-east-1
ANVIX_CACHE_WRITE=1 anvix build //website:build
```

For Cloudflare R2, use the bucket's S3 API endpoint and region `auto`. This assumes `CLOUDFLARE_ACCOUNT_ID` is set.

```sh
export ANVIX_CACHE_URL=s3://build-cache/my-project
export AWS_ENDPOINT_URL_S3="https://${CLOUDFLARE_ACCOUNT_ID}.r2.cloudflarestorage.com"
export AWS_REGION=auto
anvix build //website:build
```

To migrate, replace `rclone://team/build-cache/my-project` with `s3://build-cache/my-project` and configure endpoint, region and credentials. Anvix no longer reads rclone configuration. Matching buckets, prefixes and action keys preserve existing objects. HTTP and S3 transfers run inside the CLI without curl or rclone. HTTPS uses rustls and AWS-LC with system certificate trust.

## Provide native SDKs to Cargo

Import `host` from `anvix/platform` to select dependencies via `host.os` and `host.arch`, such as `linux` and `x86_64`. Both affect genRule cache keys. Debug and Release share results when arguments and environment omit `{profile}` and `{configuration}`.

Cargo and command rules support `env`. Use `{dep:0}` for the first dependency file and `{depdir:0}` for its directory. Suppose `:sdk` produces sdk/ready alongside lib/pkgconfig.

```ts
import { commandRun } from "anvix/core";
import { binary as cargoBinary, test as cargoTest } from "anvix/cargo";
const deps = [":sdk"] as const;
const env = {
  PKG_CONFIG_PATH: "{depdir:0}/lib/pkgconfig",
  LD_LIBRARY_PATH: "{depdir:0}/lib",
  CARGO_TARGET_DIR: ".anvix/cargo",
};
cargoBinary({ name: "app", deps, env, locked: true });
cargoTest({ name: "unit", deps, env, locked: true });
commandRun({ name: "cargo", tool: "cargo", args: [], deps, env });
```

Only the corresponding child receives `env`. If the program needs dynamic libraries outside the build environment, embed runtime search paths or set the launch environment with commandRun.

For SDK scripts producing logs or temporary markers, set `publish: ["include", "lib"]` on genRule. Paths resolve beside the main artifact. For `sdk/ready`, this publishes `sdk/ready`, `sdk/include` and `sdk/lib`. Each declared path must contain files. Include licenses and other packaging or runtime files. Omitting publish or passing an empty array preserves default behavior.

Input changes still rerun scripts. The published directory path depends only on the label, main artifact path and relative paths, contents and permissions of published files. Private log edits leave downstream PKG_CONFIG_PATH stable. Published header or library changes create a new directory. Enabling publish changes paths and can cause one downstream rebuild.

Snapshots of Cargo executables and libraries, uv wheels and file assets prefer copy-on-write with regular copies as fallback. On Btrfs, files updated during the build and at least 64 MiB in size use a 1 MiB copy buffer to avoid waiting for dirty data during cloning. This can increase writes and disk usage. Anvix builds manifests from source digests, checks metadata before and after copying and verifies outputs on subsequent hits to detect modifications.
