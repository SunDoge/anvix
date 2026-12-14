# Anvix

Anvix is a local build system that lets you define targets in TypeScript. It brings Rust, C++, Python, and frontend tasks into a single dependency graph. Anvix strictly type-checks your build scripts before running tasks in parallel and caching their outputs.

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
- **Build scripts** · [Targets and rules](website/src/content/docs/targets.md) · [TypeScript](website/src/content/docs/typescript.md) · [Toolchains](website/src/content/docs/toolchains.md) · [Cross-compilation](website/src/content/docs/cross.md)
- **Project guides** · [Rust and Cargo](website/src/content/docs/cargo.md) · [C/C++](website/src/content/docs/cpp.md) · [Python and uv](website/src/content/docs/uv.md) · [JS/TS workspaces](website/src/content/docs/workspace.md)
- **Performance** · [Caching](website/src/content/docs/cache.md) · [Concurrency](website/src/content/docs/jobs.md) · [Tracing](website/src/content/docs/trace.md)
- **Contributing** · [Anvix’s own BUILD.ts](BUILD.ts) · [Building, testing, and running the docs site](website/src/content/docs/contributing.md) · [Packaging and releases](website/src/content/docs/distribution.md)

[Apache-2.0](LICENSE)
