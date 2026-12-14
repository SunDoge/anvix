---
title: 安装与第一次构建
---

Anvix 主要支持 Linux。macOS 和 Windows 的实验版可[从 Linux 交叉构建](/cross/)。你可以直接使用已有的 Cargo 或 uv 项目，也可以在 `BUILD.ts` 里把多种语言的目标连在一起。

## 安装

[GitHub Releases](https://github.com/SunDoge/anvix/releases) 中的 v0.1.0 仅提供 Linux x86_64 GNU 预编译包，包含原生 tsrs 和 TypeScript 标准库，需要 glibc 2.35 或更高版本及 libgcc_s。后续多平台版本可按系统和架构选择压缩包，具体以该版本的附件为准。

```sh
mise use -g github:SunDoge/anvix@0.1.0
anvix --version
```

若使用 `@latest`，mise 的 `minimum_release_age` 设置可能会暂时过滤新版本。项目内固定版本可用 `mise use github:SunDoge/anvix@0.1.0`。手动安装 v0.1.0 时需保留相邻的 `libexec`。当前源码已把 tsrs 和标准库嵌入 `anvix`，只需将可执行文件放入 PATH。构建项目还需安装项目使用的工具链。

:::note[版本说明]
本站对应主分支源码。要使用 `js_workspace()` 和 `anvix tsconfig` 等新功能，请先[从源码构建](/contributing/)，将 `target/release/anvix` 放入 PATH。
:::

## 运行第一个程序

准备好 G++ 后，在一个空目录中运行以下命令。

```sh
mkdir hello-anvix
cd hello-anvix
anvix init
anvix run
```

程序会打印 `Hello from Anvix`。打开生成的 `BUILD.ts`，可以看到一个以目录名命名的 C++ 目标。把 `main.cpp` 中的问候语换成自己的内容，再运行一次。

## 构建脚本如何执行

Anvix 先用 tsrs 解析并严格检查每个包的 TypeScript 脚本，编译成 ES 模块，再用 QuickJS 执行这些模块，收集目标和依赖声明。Buck2 的 DICE 引擎根据依赖图调度任务。没有依赖关系的任务可以并行执行。

[普通 Rust 项目](/cargo/)可以直接从 Cargo 元数据导入目标。单包、单二进制项目还可以用小写 `build.ts` 声明原生代码或资源的构建步骤。

## 检查构建结果

```sh
anvix check
anvix build
anvix build
anvix trace show
```

第二次构建时观察 `HIT` 行，再用追踪报告确认哪些动作得到了复用。接下来可以阅读[目标与规则](/targets/)或[配置编辑器](/editor/)。
