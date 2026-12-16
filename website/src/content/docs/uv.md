---
title: Python 与 uv
---

PATH 中需要支持 `uv workspace list --paths` 的 uv（已验证 0.11.26）。只有 pyproject.toml、没有 Anvix 脚本和 Cargo.toml 的项目可直接使用以下命令。若同一目录同时有 Cargo.toml 和 pyproject.toml，默认使用 Cargo，可在 BUILD.ts 中同时调用 `cargoWorkspace()` 和 `uvWorkspace()`，重名时改用单独命名的规则。

```sh
anvix query
anvix plan
anvix build
anvix run -- hello
anvix test
```

- query、plan 和 check 通过 `uv workspace list --paths --offline` 发现成员，从 pyproject.toml 读取项目名、Python 版本要求、直接依赖和入口。plan 的 uvPackages 按成员路径索引。分析不会生成 uv.lock 或创建虚拟环境。
- build 对可打包项目执行 `uv build --wheel`，将 `:包名.wheel` 的产物存入内容缓存。普通应用的 `:包名.sync` 执行 `uv sync --inexact`，保留额外安装的包。同步和运行时由 uv 管理 Python、锁文件和虚拟环境。
- run 使用打包项目的 `[project.scripts]` 入口，标签为 `:脚本名`，重名时加包名前缀。没有可安装入口时识别 main.py，标签为 `:包名.run`。多个入口时请指定标签。
- test 在成员根目录和 tests/ 下查找 test*.py，生成 `:包名.test`。当项目依赖或 dev 组直接声明 pytest 时还会查找 *_test.py，并使用 pytest，否则使用 unittest。其他测试布局或依赖组可显式声明 uvTest。

`anvix init` 可生成调用 `uvWorkspace();` 的 BUILD.ts。也可以用以下规则自定义目标。project 是相对于 BUILD.ts 的目录，package 用于指定成员。locked、groups、extras 传给 uv run 和 uv sync。wheel 构建使用 uv 的独立构建环境。

```ts
import { test as uvTest, run as uvRun, wheel as uvWheel, sync as uvSync } from "anvix/uv";
uvSync({ name: "env", project: "python", locked: true });
uvRun({ name: "serve", project: "python", args: ["python", "main.py"] });
uvTest({ name: "unit", project: "python", groups: ["test"], args: ["pytest", "-q"] });
const wheel = uvWheel({ name: "dist", project: "packages/lib" });
```

uvWheel 返回可供其他目标依赖的 Artifact。uvRun、uvTest 和 uvSync 可通过 deps 接收 Rust、C++ 等目标的产物，在子进程中按 ANVIX_DEP_0、ANVIX_DEP_1 等环境变量读取。
