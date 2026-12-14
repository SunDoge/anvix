---
title: 命令行与自动补全
---

## 常用命令

| 命令 | 用途 |
| --- | --- |
| `anvix init` | 为当前目录创建构建脚本 |
| `anvix tsconfig` | 为编辑器生成 TypeScript 配置 |
| `anvix check` | 检查脚本和目标依赖 |
| `anvix query` | 列出目标 |
| `anvix affected` | 列出 Git 变更影响的目标和下游目标 |
| `anvix plan :app` | 查看目标的构建图 |
| `anvix build :app` | 构建目标 |
| `anvix run :app -- --help` | 运行目标并转发参数 |
| `anvix test` | 执行默认测试 |
| `anvix watch :app` | 监听源码变化并重建 |
| `anvix trace show` | 查看最近一次构建耗时 |

## 按 Git 变更筛选目标

```sh
anvix affected
anvix affected --since origin/main
anvix plan --affected //...
anvix build --affected //...
anvix test --since HEAD~1 //...
```

`affected` 默认检查整个工程，只打印受影响的入口标签。其他命令保留各自的默认目标范围，传入 `//...` 可检查所有包。`--affected` 比较 HEAD 与当前工作区，包含已暂存、未暂存和未被忽略的未跟踪文件。`--since` 指定比较基准。需要从分支分叉点计算时可用 `anvix affected --since "$(git merge-base HEAD origin/main)"`。

Anvix 根据声明的源码、头文件、工具路径、Cargo 本地依赖和 JS 包依赖向下游传播变更。构建被选中的入口时，未改动的上游依赖也会保留。没有匹配的变更时，入口列表为空。

构建脚本、锁文件或归属不明的改动可能选中全部候选目标。uv 成员发生变化时保守地选中 uv 目标。请为自定义命令声明所有输入和依赖，未声明的文件读取无法可靠推断。建议在 CI 保留完整测试。

## 配置补全

Anvix 使用 usage-rs 从同一份声明生成命令行解析、帮助和补全。把 `anvix` 可执行文件放入 PATH，然后选择当前 shell 的安装命令。补全直接调用 Anvix，无需单独安装 usage。

```sh
anvix help build
anvix completion fish --install
anvix completion bash --install
anvix completion zsh --install
```

安装命令会显示文件位置和加载提示。Bash 需要启用 bash-completion。省略 `--install` 可将脚本打印到标准输出。运行 `anvix completion --help` 查看支持的 shell，或用 `anvix __usage_spec__` 导出 KDL。

在新项目中先运行一次 `anvix check`。每次成功分析构建图都会刷新已加载包的目标索引 `.anvix/completions-v1`。补全根据 build、run、test 等命令筛选标签，支持 `:app`、`//pkg:target`、常用交叉编译三元组和 trace ID。按 Tab 只读取本地数据，不运行构建脚本。修改规则后可再次运行 check 刷新。用 `anvix run :app -- --help` 将帮助参数传给目标程序。
