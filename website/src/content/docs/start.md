---
title: 安装与第一次构建
description: 通过 mise 安装 Anvix，运行第一个 C++ 程序，或在已有仓库里查询目标、检查构建规则和运行测试。
---

准备好 Anvix 和项目使用的工具链后，可以[新建一个 C++ 示例](#运行第一个程序)，也可以直接[接手已有仓库](#接手已有仓库)。

## 安装

在 Linux 上使用 [mise](https://mise.jdx.dev/) 安装 CLI，然后检查版本。

```sh
mise use -g github:SunDoge/anvix@latest
anvix --version
```

团队项目建议把 `latest` 换成已验证的版本号，并去掉 `-g`，将版本固定在项目内。如果 mise 找不到刚发布的版本，检查 `minimum_release_age` 设置。

手动安装时，在 [GitHub Releases](https://github.com/SunDoge/anvix/releases) 选择对应系统和架构的压缩包，解压后把 `anvix` 所在目录加入 `PATH`。若包中包含 `libexec`，请保留它与可执行文件的相对位置。macOS 和 Windows 支持仍处于实验阶段。

:::note[使用主分支功能]
本文档跟随主分支。若已安装的 CLI 不识别本文档里的命令或 camelCase 规则，请[从源码构建](/contributing/)，再用 `anvix --version` 确认当前版本。
:::

## 运行第一个程序

安装 G++ 后，在空目录中初始化项目。

```sh
mkdir hello-anvix
cd hello-anvix
anvix init
anvix run
```

终端会打印 `Hello from Anvix`。打开生成的 `BUILD.ts`，可以看到一个以目录名命名的可执行目标。

```ts
import { glob } from "anvix/core";
import { binary as ccBinary } from "anvix/cc";
ccBinary({
  name: "hello-anvix",
  srcs: glob(["**/*.c", "**/*.cc", "**/*.cpp", "**/*.cxx"]),
});
```

`glob` 收集当前包的源文件。修改 `main.cpp` 中的问候语，再运行 `anvix run :hello-anvix`。冒号表示[当前包中的目标](/targets/)。

## 接手已有仓库

在项目根目录先检查脚本，再列出所有可构建的目标。已有 [Cargo](/cargo/) 和 [uv](/uv/) 项目可以先利用自动发现，无需运行 `init`。

```sh
anvix check
anvix query --kind build //...
```

从结果中选择一个标签。假设目标是 `//:app`，可以先查看它的直接依赖，再执行构建。

```sh
anvix query 'deps(//:app, 1)'
anvix build //:app
```

如果仓库使用了[外部源码](/external/)，构建会按需准备依赖。希望提前下载所有来源时，运行 `anvix fetch`。在 Git 仓库中，开发者和 AI Agent 还可以用以下命令缩小测试范围。

```sh
anvix query --json //...
anvix affected
anvix test --affected //...
```

## 检查构建结果

在示例目录中连续构建两次，观察日志里的 `HIT`，再查看最近一次构建的耗时。

```sh
anvix build :hello-anvix
anvix build :hello-anvix
anvix trace show
```

Anvix 先严格检查 TypeScript 脚本，再执行声明、建立依赖图。独立的目标可以并行构建。想知道某个动作为什么重新执行，可以查看[缓存决策](/cli/#构建输出)和[性能追踪](/trace/)。
