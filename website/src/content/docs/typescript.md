---
title: TypeScript 类型检查
---

## 规则命名与导入

构建脚本中的函数和属性使用 camelCase。可以直接调用全局函数，也可以从语言模块导入简短的名字。两种写法引用同一个函数，参数和返回类型一致。

```ts
import { binary, library } from "anvix/cc";
import { binary as rustBinary } from "anvix/cargo";

const math = library({ name: "math", srcs: ["math.cpp"] });
binary({ name: "demo", srcs: ["main.cpp"], deps: [math] });
rustBinary({ name: "cli", package: "cli" });
```

| 模块                                                  | 导出的规则                                  |
| ----------------------------------------------------- | ------------------------------------------- |
| `anvix/cc`                                            | `binary`、`library`、`shared`、`test`       |
| `anvix/cargo`                                         | `workspace`、`binary`、`library`、`test`    |
| `anvix/uv`                                            | `workspace`、`sync`、`wheel`、`run`、`test` |
| `anvix/lisette` | `binary`, `library`, `check`, `test` |
| `anvix/go`、`anvix/zig`、`anvix/dart`、`anvix/dotnet` | `binary`、`test`                            |
| `anvix/java`                                          | `binary`                                    |
| `anvix/proto`                                         | `descriptor`                                |

升级时将 `cc_binary` 改为 `ccBinary`，`config_setting` 改为 `configSetting`，`filegroup` 改为 `fileGroup`，`genrule` 改为 `genRule`。旧函数名已移除。目标标签、查询中的规则类型和 JSON 字段保持原样。例如，查找 `ccBinary` 声明的目标仍用 `anvix query --kind cc_binary`。更新 CLI 后运行 `anvix tsconfig` 刷新编辑器配置。

## 检查范围与执行环境

每个包的入口和 `rules/` 下全部 `.ts` 文件一起交给 tsrs，包括未导入的模块和声明文件。共享函数放在包内 `rules/` 下，用相对路径导入，例如 `import { filters } from "./rules/video.ts"`。规则目录只接受 TypeScript。不要在构建声明中使用 `@ts-nocheck`、`@ts-ignore` 或 `@ts-expect-error`。

两套入口使用内置 [编译选项](https://github.com/SunDoge/anvix/blob/main/template.json) 和对应的 [规则 SDK](https://github.com/SunDoge/anvix/blob/main/sdk/core.ts) 或 [Cargo 声明](https://github.com/SunDoge/anvix/blob/main/sdk.d.ts)。项目 tsconfig 和同名声明文件不会覆盖检查策略。开启 strict、索引访问检查、精确可选属性和声明文件检查。显式 any 和类型断言仍遵循 TypeScript 语义。QuickJS 只能导入本次编译产生的模块。所有选中包及其依赖都通过分析后才调度动作。Anvix 在进程内调用 tsrs，虚拟文件系统只包含本包构建脚本、内置配置、SDK 和标准库。编译器直接把 ESM 交给 QuickJS，并按输入、编译选项、SDK 和 CLI 指纹将模块集合持久化到本地缓存。QuickJS 在每次分析时执行 ESM。

构建脚本默认使用 ES2022 标准库。CLI 按文件压缩内置的 TypeScript 声明，首次读取时解压，后续检查可在同一进程中复用。检查构建脚本无需安装 npm 包或联网。独立运行 `anvix tsrs --` 时仍可通过 `--lib` 选择 DOM 或 WebWorker 等声明。

## 文件级增量类型检查

每次编译成功后，Anvix 把 tsrs 的 `.tsbuildinfo` 和这次生成的 ESM 一起保存。整个包命中缓存时直接加载模块。修改某个脚本后，tsrs 会根据内容、导入关系和类型签名重新检查受影响的文件，复用其余文件的语义诊断和未变的输出。修改全局声明可能让整个包重查。工作区增删或移动文件时会重新分析并展开 glob。

daemon、watch 和独立 CLI 进程共享工作区缓存。类型错误不会覆盖上次成功的状态。缓存损坏且无法恢复时会完整检查。输入文件列表、SDK、编译选项或 CLI 变化时，只能复用与这些条件一致的缓存。`anvix clean` 会清除增量状态。

`anvix trace show` 显示本次检查和复用的文件数，包含规则 SDK，排除内置标准库。`anvix trace json` 中的 `ts-check` 事件按文件标记 `checked` 或 `reused`。这些事件标注诊断复用情况，耗时看 `frontend`。整个包命中时不会生成文件级事件。

## 拆分项目规则

把自定义规则放在当前包的 `rules/` 下，每个模块导出自己提供的函数。例如，可以把编译选项和目标声明一起封装。

```ts title="rules/native.ts"
export function nativeApp(name: string, srcs: readonly string[]) {
  return ccBinary({ name, srcs, flags: ["-Wall"] });
}
```

```ts title="BUILD.ts"
import { nativeApp } from "./rules/native.ts";

const app = nativeApp("hello", ["main.cpp"]);
```

在 Anvix 自己的仓库里，`sdk/` 保存内置规则源码，`rules/` 保存这个项目使用的自定义规则。`sdk/modules/` 下的模块随 CLI 一起交付，`WORKSPACE.ts` 和 `BUILD.ts` 可用 `import { rust } from "anvix/rust"` 等语句导入。CLI 将其余全局规则合成一个脚本。`anvix init` 生成的 `rules.ts` 是这个脚本的编辑器副本。自定义规则请放在 `rules/` 里，编辑副本不会改变构建行为。
