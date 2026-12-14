---
title: 目标、标签与规则
---

## 如何引用目标

工作区目录默认为当前目录。根目标可写作 `hello`、`:hello` 或 `//:hello`。目录名有歧义时用显式标签。跨包引用写作 `//lib:greeting`。`//pkg:all` 选择包内全部目标，`//...` 递归扫描工作区，跳过隐藏目录、node_modules、target 和有 `.anvixroot` 标记的嵌套工作区。工程目录放在命令后面，程序实参放在 `--` 后面。

## 运行仓库中的示例

在 Anvix 源码仓库根目录执行以下命令。

```sh
./anvix check examples/graph
./anvix query examples/graph //...
./anvix build examples/graph :hello :greeting_test
./anvix run examples/graph hello
./anvix test examples/graph //...
./anvix watch examples/graph :hello
```

`run` 应打印 `Hello from Anvix`。在 `watch` 运行时修改 examples/graph/lib/message.txt 可观察生成、编译、归档和重新链接。用 Ctrl-C 退出。

- `check` 默认递归检查工作区。`query` 列出所选目标及传递依赖，`plan` 输出 JSON 图。这三个命令不执行项目构建动作。重复目标、未知引用和依赖环会报错。
- 用 `cargo_workspace` 导入工作区，或用 `cargo_binary`、`cargo_library`、`cargo_test` 单独声明目标。详见[接入 Cargo 项目](/cargo/)。
- `genrule` 在包目录运行工具，每个 `args` 元素是独立参数。可使用 `{src:0}`、`{dep:0}`、`{out}`、`{dir}`、`{profile}` 引用输入、依赖产物、输出文件、动作目录及 Cargo 配置名。示例见 [lib/BUILD.ts](https://github.com/SunDoge/anvix/blob/main/examples/graph/lib/BUILD.ts)。
- `command_test` 支持将产物用作工具或参数，在依赖成功后执行，退出码非零时失败。设置 `manual: true` 后仅在显式选择时执行。
- 使用 [规则 SDK](https://github.com/SunDoge/anvix/blob/main/sdk/core.ts) 的 `rule<Options, Info>` 定义自定义规则。每次 `ctx.actions.run` 生成一个有独立缓存的目标。默认使用调用方的目标名，中间动作须指定不同名称。返回的 Provider 可以携带类型化元数据和 Artifact，作为其他规则的依赖。跨包仍用标签引用主产物。见 [发行包规则](https://github.com/SunDoge/anvix/blob/main/rules/distribution.ts)。
