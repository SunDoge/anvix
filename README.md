# Anvix

Anvix 是一个用 TypeScript 声明构建目标的本地构建系统。它能把 Rust、C++、Python 和前端任务放进同一张依赖图，先严格检查构建脚本，再并行执行任务并缓存产物。

## 快速开始

在装有 [mise](https://mise.jdx.dev/) 和 G++ 的 Linux x86_64 环境中运行以下命令。

```sh
mise use -g github:SunDoge/anvix@0.1.0
mkdir hello-anvix && cd hello-anvix
anvix init
anvix run
```

`anvix init` 生成 `BUILD.ts` 和 `main.cpp`。`anvix run` 编译并运行程序，输出 `Hello from Anvix`。

文档对应主分支。使用新版功能请[从源码构建](website/src/content/docs/contributing.md)。macOS 和 Windows 支持仍处于实验阶段，预编译包见 [GitHub Releases](https://github.com/SunDoge/anvix/releases)。

## 文档

- **入门**　[安装](website/src/content/docs/start.md) · [命令行](website/src/content/docs/cli.md) · [编辑器补全](website/src/content/docs/editor.md)
- **构建脚本**　[目标与规则](website/src/content/docs/targets.md) · [TypeScript](website/src/content/docs/typescript.md) · [工具链](website/src/content/docs/toolchains.md) · [交叉编译](website/src/content/docs/cross.md)
- **项目指南**　[Rust 与 Cargo](website/src/content/docs/cargo.md) · [C/C++](website/src/content/docs/cpp.md) · [Python 与 uv](website/src/content/docs/uv.md) · [JS/TS 工作区](website/src/content/docs/workspace.md)
- **性能**　[缓存](website/src/content/docs/cache.md) · [并发控制](website/src/content/docs/jobs.md) · [性能追踪](website/src/content/docs/trace.md)
- **参与开发**　[本仓库的 BUILD.ts](BUILD.ts) · [构建、测试与文档站](website/src/content/docs/contributing.md) · [打包与发布](website/src/content/docs/distribution.md)

[Apache-2.0](LICENSE)
