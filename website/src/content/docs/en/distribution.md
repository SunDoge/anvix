---
title: Packaging and releases
---

Run `./anvix build :dist` to create a cached distribution. Export it to a new directory with the following command.

```sh
./anvix run :anvix -- bundle target/anvix-linux-x86_64
env -i PATH=/missing "$PWD/target/anvix-linux-x86_64/anvix" check examples/graph
```

Only `anvix` is required at runtime. Copy it to a Linux host with compatible architecture and system libraries, preserving execute permissions. Distribute `LICENSE`, `tsrs-LICENSE` and `tsrs-NOTICE` alongside it. Pure C/C++ projects can run check, plan and query offline without Rust, Node or npm. Cargo rules require Cargo metadata. Actual builds need project toolchains and SDKs.

`BUILD.ts` and `build.ts` use the embedded compiler and ignore `TSRS` and `TSRS_LIB_PATH`. Explicit `tool: "tsrs"` declarations run the embedded tsc driver in a separate `anvix tsrs -- …` process with real files and project arguments. Check the version with `anvix tsrs -- --version`.

## Releases

The [release workflow](https://github.com/SunDoge/anvix/blob/main/.github/workflows/release.yml) runs on every push to `main`. Routine development requires no manual version bumps or special commit titles.

1. After ordinary commits reach `main`, release-plz computes the next version from the previous Git tag and commit history. Releasable changes create or update a release PR covering `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md`.
2. Maintainers review the version and changelog before merging. Keep the bot's `release-plz-` branch prefix so release-plz can identify release commits via associated PRs.
3. Merging triggers the next run. release-plz creates a `v<version>` tag and draft GitHub Release. Five Ubuntu jobs build and verify CLI archives in parallel. The publishing job gathers assets and generates checksums only after all five succeed.

All Rust crates inherit `workspace.package.version` from the root `Cargo.toml` via `version.workspace = true`. release-plz updates the shared version and CI checks every member.

The [release configuration](https://github.com/SunDoge/anvix/blob/main/release-plz.toml) creates GitHub Releases only for `crates/anvix`. Internal crates track changes with individual `<crate>-v<version>` tags. Internal-only changes count toward the CLI version and changelog. The workspace does not publish to crates.io.

On first setup, check **Allow GitHub Actions to create and approve pull requests** under **Workflow permissions** in [Actions settings](https://github.com/SunDoge/anvix/settings/actions). The workflow creates and updates PRs using `GITHUB_TOKEN`. Maintainers decide when to merge.

### Release assets

| System      | Architecture  | Asset                                    |
| ----------- | ------------- | ---------------------------------------- |
| Linux GNU   | x86_64        | `anvix-x86_64-unknown-linux-gnu.tar.gz`  |
| Linux GNU   | ARM64         | `anvix-aarch64-unknown-linux-gnu.tar.gz` |
| macOS       | Apple Silicon | `anvix-aarch64-apple-darwin.tar.gz`      |
| macOS       | Intel         | `anvix-x86_64-apple-darwin.tar.gz`       |
| Windows GNU | x64           | `anvix-x86_64-pc-windows-gnu.tar.gz`     |

The standalone Rust workspace in `tools/xtask` builds the CLI with `cargo zigbuild --locked --release`. It has its own lockfile and no Anvix crate dependencies. To reproduce a release archive from the repository root on Linux, install Zig, cargo-zigbuild, LLVM and the target Rust standard library. Set `LLVM_STRIP` if the tool is installed under a versioned name.

```sh
LLVM_STRIP=llvm-strip-18 cargo xtask release x86_64-unknown-linux-gnu target/dist
# After building all five targets into the same directory
cargo xtask checksums target/dist
```

The Linux glibc baseline is 2.35. The task uses `--strip-unneeded` for Linux and Windows and `--strip-all` for macOS. It verifies the extracted binary format, architecture and notices before exporting each archive. Only the Linux x86_64 CLI runs, solely to check `--version`. CI handles BUILD file checks and self-hosting separately. macOS and Windows remain experimental.

Builds use the tagged commit. Before uploading five archives and `SHA256SUMS`, the workflow confirms the tag still matches and the release is still a draft. It downloads and verifies draft assets before publishing.

### Retry failures

If building or uploading fails after draft creation, choose **Re-run failed jobs** in the original workflow. A full rerun resumes packaging only for a matching draft whose tag points to the pushed commit or the merge commit's second parent (the release PR branch tip). Manual runs on `main` follow the same conditions.

## License

Anvix uses the [Apache License 2.0](https://github.com/SunDoge/anvix/blob/main/LICENSE) (`Apache-2.0`). Third-party components retain their own licenses and notices.
