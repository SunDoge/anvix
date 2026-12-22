# Anvix

Anvix is a type-safe, incremental build system for polyglot projects, designed for developers and AI agents.

Define targets in TypeScript or try [Tyle](https://github.com/SunDoge/tyle) one package at a time. Keep using Cargo, uv, and Bun alongside C and C++. Anvix strictly type-checks build scripts before execution and uses a shared dependency graph to reuse cached work.

Use one CLI to discover targets with `anvix query --json`, find targets affected by your edits with `anvix affected`, and understand cache decisions with `anvix explain`.

This repository maintains both frontends for [workspace configuration](WORKSPACE.tyl) and [build rules](BUILD.tyl). The repository launcher and CI default to Tyle. Run `ANVIX_FRONTEND=ts ./anvix build :anvix` to use TypeScript. The installed CLI still prefers TypeScript when both graph files exist.

## Core design principles

- **Explicit.** Users choose tools, dependencies, and build methods. An option must never silently switch the build backend.
- **Clear.** Each provider defines its own types and options so the type checker can reject invalid combinations before execution whenever possible.
- **Composable.** Rules return typed `Artifact` or `Provider` values that users can combine through variables, functions, and modules.

## Quick start

On x86_64 Linux with [mise](https://mise.jdx.dev/) and G++ installed, run the following commands.

```sh
mise use -g github:SunDoge/anvix@0.1.0
mkdir hello-anvix && cd hello-anvix
anvix init
anvix run
```

`anvix init` creates `BUILD.ts` and `main.cpp`. `anvix run` compiles and runs the program, which prints `Hello from Anvix`.

The documentation tracks the `main` branch. To try the latest features, [build from source](website/src/content/docs/contributing.md). Support for macOS and Windows is experimental. Prebuilt binaries are available on [GitHub Releases](https://github.com/SunDoge/anvix/releases).

## Documentation

The guides below are in Chinese.

- **Getting started** · [Installation](website/src/content/docs/start.md) · [CLI](website/src/content/docs/cli.md) · [Editor completion](website/src/content/docs/editor.md)
- **Build scripts** · [Targets and rules](website/src/content/docs/targets.md) · [TypeScript](website/src/content/docs/typescript.md) · [External sources and patches](website/src/content/docs/external.md) · [Toolchains](website/src/content/docs/toolchains.md) · [Cross-compilation](website/src/content/docs/cross.md)
- **Project guides** · [Rust and Cargo](website/src/content/docs/cargo.md) · [C/C++](website/src/content/docs/cpp.md) · [Python and uv](website/src/content/docs/uv.md) · [JS/TS workspaces](website/src/content/docs/workspace.md)
- **Performance** · [Caching](website/src/content/docs/cache.md) · [Concurrency](website/src/content/docs/jobs.md) · [Tracing](website/src/content/docs/trace.md)
- **Contributing** · [Anvix’s own BUILD.tyl](BUILD.tyl) · [Building, testing, and running the docs site](website/src/content/docs/contributing.md) · [Packaging and releases](website/src/content/docs/distribution.md)

[Apache-2.0](LICENSE)
