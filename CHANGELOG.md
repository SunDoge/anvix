# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.6.2](https://github.com/SunDoge/anvix/compare/v0.6.1...v0.6.2) - 2026-12-29

### Added

- *(cli)* select Tyle or TypeScript with --frontend and --fe
- *(cli)* pass structured JSON input to Tyle and TypeScript build scripts
- *(package)* sign update manifests and verify release assets with Ed25519

### Other

- *(deps)* update Tyle to 0.4.1 on main

## [0.6.1](https://github.com/SunDoge/anvix/compare/v0.6.0...v0.6.1) - 2026-12-29

### Added

- *(package)* generate bsdiff and zstd deltas with a standalone Rust client

## [0.6.0](https://github.com/SunDoge/anvix/compare/v0.5.2...v0.6.0) - 2026-12-27

### Added

- *(tyle)* [**breaking**] require explicit SDK imports and named Rust binary configuration

### Other

- *(engine)* reduce graph analysis, cache verification and tracing overhead

## [0.5.2](https://github.com/SunDoge/anvix/compare/v0.5.1...v0.5.2) - 2026-12-25

### Fixed

- *(platform)* propagate child directory errors with jwalk 0.9

### Other

- update Cargo.lock dependencies
- Merge pull request #29 from SunDoge/dependabot/cargo/windows-sys-0.101.0
- Merge pull request #28 from SunDoge/dependabot/cargo/jwalk-0.9.0
- *(deps)* bump windows-sys from 0.61.2 to 0.101.0
- *(deps)* bump jwalk from 0.8.1 to 0.9.0
- *(deps)* bump the rust-dependencies group across 1 directory with 13 updates

## [0.5.1](https://github.com/SunDoge/anvix/compare/v0.5.0...v0.5.1) - 2026-12-25

### Added

- *(package)* cross-package NSIS installers, validate Windows paths and index DLLs
- *(inspect)* report ELF sizes, compare baselines and trace LLD retention chains
- *(tyle)* enable incremental checks, trace compiler reuse and add bundle rules
- *(tyle)* expose the Tyle formatter and language server through the CLI
- *(tyle)* default repository builds and CI to Tyle and migrate examples
- *(package)* add explicit GNU and LLVM strip rules for TypeScript and Tyle

### Fixed

- *(platform)* expand command path placeholders with host separators
- *(platform)* resolve Windows tools and normalize host paths across builds

### Other

- Merge pull request #26 from SunDoge/dependabot/cargo/ruzstd-0.9.1
- *(deps)* bump ruzstd from 0.8.3 to 0.9.1

## [0.5.0](https://github.com/SunDoge/anvix/compare/v0.4.0...v0.5.0) - 2026-12-20

### Added

- *(tyle)* [**breaking**] support workspace declarations and expand typed build providers
- *(tyle)* [**breaking**] upgrade to 0.2 and use typed rule defaults
- *(tyle)* integrate typed SDK and optimize rule evaluation

### Other

- *(cargo)* bootstrap Buck2 from sparse directory sources
- *(git)* share sparse clone objects across workspaces

## [0.4.0](https://github.com/SunDoge/anvix/compare/v0.3.1...v0.4.0) - 2026-12-18

### Added

- *(tyle)* maintain dual build frontends and profile native rule loading
- *(repo)* pin local Git and Cargo revisions and publish in dependency order
- *(tyle)* build release archives with typed Tyle rules
- *(tyle)* evaluate typed BUILD.tyl rules in the build graph
- *(vendor)* save and restore Git revisions across workspaces
- *(tyle)* embed Tyle compiler and support local development
- *(vendor)* support editable Git dependencies and SSH push URLs
- *(native)* support verified prebuilt SDKs and cross-platform runtime packaging
- *(sdk)* add SHA-256 and SHA-512 and support byte views in hash helpers
- *(cli)* audit unsafe Bash targets and their dependencies

### Other

- *(cli)* represent target actions with bitflags
- *(cli)* [**breaking**] rename vendor to repo for multi-repository development
- *(native)* simplify runtime inspection and SDK extraction

## [0.3.1](https://github.com/SunDoge/anvix/compare/v0.3.0...v0.3.1) - 2026-12-16

### Added

- *(sdk)* add explicit unsafe blocks for Bash rules
- support native sysroots, executable providers, workspace scripts and Docker builds

## [0.3.0](https://github.com/SunDoge/anvix/compare/v0.2.2...v0.3.0) - 2026-12-16

### Added

- add single-host systemd deployments, package checksums and typed build helpers
- *(test)* add a typed rule test runner with platform analysis, snapshots and coverage
- [**breaking**] require explicit SDK imports and support pinned npm rules, signing and glibc targets

### Fixed

- *(runtime)* forward import attributes to the rquickjs 0.15 resolver

### Other

- *(engine)* batch typed rule declarations, load SDK modules on demand and reuse unchanged build roots
- Merge pull request #12 from SunDoge/dependabot/cargo/base64-0.23.1
- Merge pull request #14 from SunDoge/dependabot/cargo/notify-9.0.0
- *(deps)* bump notify from 8.2.2 to 9.0.0
- *(deps)* bump base64 from 0.22.1 to 0.23.1

## [0.2.2](https://github.com/SunDoge/anvix/compare/v0.2.1...v0.2.2) - 2026-12-15

### Added

- *(cache)* share build artifacts across worktrees and add cache statistics and garbage collection

### Other

- *(workspace)* extract packaging, cache, remote transport and tracing crates

## [0.2.1](https://github.com/SunDoge/anvix/compare/v0.2.0...v0.2.1) - 2026-12-15

### Added

- *(package)* bundle and inspect transitive runtime libraries
- *(package)* build and export cross-platform application archives and installers

### Other

- *(daemon)* speed up no-op builds and persist Cargo dep-info checks

## [0.2.0](https://github.com/SunDoge/anvix/compare/v0.1.4...v0.2.0) - 2026-12-15

### Added

- *(lisette)* support Lisette toolchains, project discovery and cross-compilation
- *(sources)* lock Git revisions and support local overrides and external targets
- *(graph)* [**breaking**] add configurable targets and petgraph dependency queries
- *(cargo)* support pinned external sources as stable path dependencies

## [0.1.4](https://github.com/SunDoge/anvix/compare/v0.1.3...v0.1.4) - 2026-12-14

### Added

- *(workspace)* fetch and patch Git and HTTP sources

## [0.1.3](https://github.com/SunDoge/anvix/compare/v0.1.2...v0.1.3) - 2026-12-14

### Fixed

- *(platform)* declare missing macOS certificate imports for cross-compilation

### Other

- format workspace files with oxfmt

## [0.1.2](https://github.com/SunDoge/anvix/compare/v0.1.1...v0.1.2) - 2026-12-14

### Added

- _(cache)_ compress remote cache artifacts with configurable Zstd providers
- manage workspaces with typed toolchain providers and support Bazel remote caching
- _(cli)_ add tracing-based progress, JSON output and cache explanations
- _(cache)_ use OpenDAL and rustls for HTTP and S3 artifact storage

### Other

- _(release)_ synchronize crate versions through workspace inheritance
- _(daemon)_ extend the idle timeout to three hours
- _(typescript)_ compress embedded declarations and load them on demand
- _(workspace)_ move the CLI and integration tests into crates/anvix

## [0.1.1](https://github.com/SunDoge/anvix/compare/v0.1.0...v0.1.1) - 2026-12-14

### Added

- cross-build CLI releases for Linux, macOS and Windows
- add typed workspace tasks and incremental build scheduling

### Other

- automate release PRs and CLI publishing with release-plz
- pin the verified mise install command for fresh releases

## [0.1.0](https://github.com/SunDoge/anvix/releases/tag/v0.1.0) - 2026-12-13

Install on Linux x86_64 (glibc 2.35+, libgcc_s) with `mise use -g github:SunDoge/anvix@0.1.0`. Keep `libexec` next to `anvix` when extracting manually.

### Added

- enable workspace daemons by default and ship cross compilation, completions and mise archives

### Other

- Add host toolchains, stable SDK outputs, native Cargo builds, a workspace daemon and build tracing
- Integrate Cargo and uv workspaces with automatic target discovery and typed rules
- Bootstrap Anvix with typed TypeScript rules, DICE and local content caching
- Initial Anvix build.ts CLI with mixed-language Cargo examples and integration tests
