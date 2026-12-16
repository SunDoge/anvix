---
title: TypeScript 类型检查
---

## 规则命名与导入

每个文件都需要显式导入使用的规则、类型和 provider。只依赖类型时使用 `import type`。CLI 不再向脚本注入全局规则。

编译器按导入关系加载内置 SDK 模块，包括仅用于类型的导入和间接依赖。检查 `BUILD.ts` 时，包内 `rules/` 目录下的所有 TypeScript 文件仍会接受完整类型检查，包括未被导入的文件。

构建图求值时，读取 `Date`（包括解析固定日期）或 `performance`、调用 `Math.random()` 都会报错。此限制也适用于导入的模块。运行时不提供 `WeakRef`、`FinalizationRegistry`、`Atomics` 和 `SharedArrayBuffer`。需要时间戳或种子时，把固定值写入受版本控制的规则模块，或将数据文件声明为动作输入。独立运行规则测试时可以使用标准时间和随机数 API。

```ts
import { binary, library } from "anvix/cc";
import { binary as rustBinary } from "anvix/cargo";

const math = library({ name: "math", srcs: ["math.cpp"] });
binary({ name: "demo", srcs: ["main.cpp"], deps: [math] });
rustBinary({ name: "cli", package: "cli" });
```

| 模块                                                  | 导出的规则                                  |
| ----------------------------------------------------- | ------------------------------------------- |
| `anvix/hash` | `blake3`, `sha256`, `sha512` |
| `anvix/core` | `genRule`, `glob`, `fileGroup`, `alias`, `packageDefaults`, `rule`, `toolBuild`, `commandRun`, `commandTest`, `Artifact`, `Executable`, `Provider`, `Label` |
| `anvix/npm` | `npm` |
| `anvix/test` | `ruleTest`, `test`, `it`, `describe`, `expect`, `mock`, `spyOn` |
| `anvix/testing` | `analyze` |
| `anvix/config` | `configSetting`, `select` |
| `anvix/platform` | `host`, `target`, `config` |
| `anvix/workspace` | `workspace`, `jsWorkspace`, `packageScript`, `cache` |
| `anvix/scripts` | `scriptRun`, `scriptTest` |
| `anvix/unsafe` | `unsafe` |
| `anvix/http` | `http.file`, `http.archive` |
| `anvix/native` | `native.prebuilt`, `native`、`library`、`sysroot` |
| `anvix/cc`                                            | `binary`、`library`、`shared`、`test`       |
| `anvix/docker`                                        | `docker.file`, `build`, `save`, `archive`    |
| `anvix/cargo`                                         | `workspace`、`binary`、`library`、`test`    |
| `anvix/uv`                                            | `workspace`、`sync`、`wheel`、`run`、`test` |
| `anvix/lisette` | `binary`, `library`, `check`, `test` |
| `anvix/zig` | `zig`、`toolchain`、`binary`、`test` |
| `anvix/go`、`anvix/dart`、`anvix/dotnet` | `binary`、`test`                            |
| `anvix/java`                                          | `binary`                                    |
| `anvix/proto`                                         | `descriptor`                                |

旧脚本可以用别名保留调用方式，例如 `import { binary as ccBinary } from "anvix/cc"`。在 `rules/*.ts` 内用 `import type { Artifact, Provider } from "anvix/core"` 导入类型。小写 `build.ts` 从 `anvix/legacy` 导入 `build`。升级后运行 `anvix tsconfig` 刷新编辑器配置。

## 临时使用 Bash

工具还没有专用 Provider 时，可以在 `unsafe` 块里声明命令。回调在分析阶段同步执行，可以返回产物。只有执行目标时才会启动 Bash，以当前用户的权限在包目录中运行。这个块方便审查和逐步替换脚本，不提供沙箱，也不限制已有的命令 API。

```ts title="BUILD.ts"
import { unsafe } from "anvix/unsafe";
import { commandRun } from "anvix/core";

const report = unsafe(({ bash }) => {
  const prepare = bash.build({ name: "prepare", script: "mkdir -p work" });
  bash.test({ name: "verify", file: "scripts/verify.sh" });
  bash.run({ name: "inspect", script: 'ls -la "$1"', args: ["work"] });
  return bash.build({
    name: "report",
    after: [prepare],
    script: 'wc -l < "$1" > "$ANVIX_OUT"',
    srcs: ["README.md"],
    args: ["{src:0}"],
    out: "lines.txt",
  });
});

commandRun({ name: "show", tool: "cat", args: [report] });
```

```sh
anvix run :show
anvix run :inspect
anvix test :verify
```

- 内联 `script` 和包内脚本路径 `file` 二选一，均使用 `bash -euo pipefail`。脚本文件会自动计入输入。通过 `args` 传递数据和产物，在脚本里用 `"$1"` 或 `"$@"` 读取，避免把数据直接拼进脚本。Anvix 会展开参数里的占位符，脚本正文保持原样。给字符串参数加上 `{literal}` 前缀可以跳过展开。
- `bash.build` 每次构建目标时都会运行。省略 `out` 时返回可供 `after` 使用的步骤。声明 `out` 后，把产物写入 `"$ANVIX_OUT"`。加上 `package: true` 即可通过 `anvix package` 导出。只想手动触发的操作请用 `bash.run`。
- `bash.generate` 要求声明 `out` 并启用缓存。仅用于输入已完整声明、输出确定的生成任务。Anvix 无法自动发现脚本读取的任意文件、调用的外部工具或继承的环境变量。后续用类型化规则替换整个块时，保留返回的产物接口即可。

## 把二进制产物用作工具

Rust、C/C++、Go、Zig、Dart、Lisette、Java 和 .NET 的二进制规则都返回 `Executable`。它在 `Artifact` 上增加两个方法，同一个函数可以接收不同语言构建的程序。自定义 `toolBuild` 需声明输出并设置 `executable: true`。

```ts title="BUILD.ts"
import { type Executable } from "anvix/core";
import { binary } from "anvix/go";

function schemaTasks(generator: Executable) {
  generator.run({ name: "verify", args: ["verify"] });
  return generator.generate({
    name: "schema",
    srcs: ["schema.toml"],
    args: ["generate", "{src:0}", "--output", "{out}"],
    out: "schema.json",
  });
}

const schema = schemaTasks(binary({ name: "codegen", pkg: "./cmd/codegen" }));
```

用 `anvix run :verify` 显式执行命令。用 `anvix build :schema` 生成文件，其他规则可以直接使用返回的 Artifact。要正确复用缓存，需声明生成器读取的所有输入。Anvix 会使用 Java 和 .NET 规则声明的启动器，交叉编译时为宿主机构建生成工具。Rust 用法见 [Cargo 与 xtask](/cargo/)。

## 在构建规则中使用 npm 包

在 `WORKSPACE.ts` 中锁定具体版本，在 `BUILD.ts` 或其 `rules/**/*.ts` 辅助模块中导入包的根入口。工作区先执行，因此 `WORKSPACE.ts` 本身不能导入这些包。应用程序的依赖仍由自己的包管理器管理。

```ts title="WORKSPACE.ts"
import { workspace } from "anvix/workspace";
import { npm } from "anvix/npm";

workspace({
  name: "demo",
  dependencies: [npm({ name: "ts-pattern", version: "5.8.0" })],
});
```

```ts title="BUILD.ts"
import { match } from "ts-pattern";
import { target } from "anvix/platform";
import { genRule } from "anvix/core";

const out = match(target.os)
  .with("windows", () => "demo.exe")
  .otherwise(() => "demo");

genRule({ name: "demo", tool: "cp", srcs: ["input"], args: ["{src:0}", "{out}"], out });
```

运行 `anvix check`，将生成的 `anvix.lock` 提交到仓库。修改依赖后运行 `anvix tsconfig` 刷新编辑器类型声明。两个命令都会解析依赖。Anvix 按注册表提供的 SHA-512 校验压缩包，复用构建缓存，并把锁定信息纳入编译缓存键。CI 可设置 `ANVIX_LOCKED=1` 禁止修改锁文件。缓存预热后可加上 `ANVIX_OFFLINE=1` 禁止下载。

首版支持自带类型声明、没有其他运行时依赖的独立 ESM 包，包括带作用域的包名。包内代码只能相对导入本包文件。暂不支持 CommonJS、Node 内置模块及类型、子路径导入、传递依赖和安装脚本。无需安装 Node.js 或 Bun。可选的 `registry` 字段可指定 HTTPS 注册表，要求提供 SHA-512 和同源压缩包，不支持重定向。请只导入可信的包。

### 用 Valibot 校验配置

在 `WORKSPACE.ts` 的 `workspace({ dependencies: [...] })` 中加入以下依赖。Anvix 允许包声明可选的 peer 依赖，例如 Valibot 的 TypeScript 依赖。必需的 peer 依赖仍会报错。

```ts title="WORKSPACE.ts"
import { workspace } from "anvix/workspace";
import { npm } from "anvix/npm";

const valibot = npm({ name: "valibot", version: "1.6.0", opaqueTypes: ["Blob", "File"] });
workspace({ name: "demo", dependencies: [valibot] });
```

`opaqueTypes` 只在该包的入口声明文件中导入类型名。声明文件仍会完整检查，构建脚本不会获得全局变量或浏览器 API。可在 QuickJS 里校验普通数据。请避开依赖浏览器构造函数的 `v.blob()`、`v.file()` 和 `v.url()`。

```ts title="BUILD.ts"
import * as v from "valibot";

const Config = v.strictObject({
  name: v.pipe(v.string(), v.nonEmpty()),
  debug: v.optional(v.boolean(), false),
});

type Config = v.InferOutput<typeof Config>;
const config: Config = v.parse(Config, { name: "demo" });
```

## 读取构建配置

沿用上面的 Valibot 依赖，从包目录下的 Cargo.toml 读取工作区版本。这里的 `release/channel.json` 包含一个 JSON 字符串，例如 `"stable"`。省略第二个参数时，两个读取函数都返回 `unknown`。传入校验函数时，返回类型由该函数推断。

```ts title="BUILD.ts"
import * as v from "valibot";
import { readToml } from "anvix/toml";
import { readJson } from "anvix/json";
import { join } from "anvix/path";
import { satisfies } from "anvix/semver";
import { blake3 } from "anvix/hash";

const Manifest = v.object({
  workspace: v.object({ package: v.object({ version: v.string() }) }),
});
const manifest = readToml("Cargo.toml", (data) => v.parse(Manifest, data));
const version = manifest.workspace.package.version;
const channel = readJson(join("release", "channel.json"), (data) => v.parse(v.string(), data));
if (!satisfies(version, "^1.0")) throw new Error(version);
const releaseId = blake3(JSON.stringify([version, channel]));
```

Anvix 在分析时跟踪读取的文件。任一文件发生变化后，下次构建会重新分析。路径以当前构建包为基准，即使读取发生在共享规则中也是如此。只接受包内的 UTF-8 普通文件，单文件上限为 8 MiB。TOML 日期和时间转换为字符串，超出 JavaScript 安全整数范围的 TOML 整数会报错。

`anvix/path` 提供 `join`、`normalize`、`relative`、`dirname`、`basename` 和 `extname`，只处理以 `/` 分隔的相对路径，不访问磁盘。`satisfies` 按 Cargo 版本要求匹配，`compare` 忽略构建元数据并返回 -1、0 或 1。

## 计算文本和字节摘要

`anvix/hash` 由 Rust 实现，返回小写十六进制字符串。字符串按 UTF-8 编码，`Uint8Array` 只计算当前视图内的字节，包括零字节。传入路径字符串会计算路径文本的摘要。要为构建产物生成校验文件，请使用 [anvix package](/packaging/)。

```ts
import { blake3, sha256, sha512 } from "anvix/hash";

const bytes = new Uint8Array([0, 97, 98, 99, 0]);
const abc = bytes.subarray(1, 4);
const same = sha256(abc) === sha256("abc"); // true
const digest = sha512(bytes);
const key = blake3(abc);
```

## 检查范围与执行环境

每个包的入口和 `rules/` 下全部 `.ts` 文件一起交给 tsrs，包括未导入的模块和声明文件。共享函数放在包内 `rules/` 下，用相对路径导入，例如 `import { filters } from "./rules/video.ts"`。规则目录只接受 TypeScript。不要在构建声明中使用 `@ts-nocheck`、`@ts-ignore` 或 `@ts-expect-error`。

两套入口使用内置 [编译选项](https://github.com/SunDoge/anvix/blob/main/template.json) 和对应的 [规则 SDK](https://github.com/SunDoge/anvix/blob/main/sdk/modules/core.ts) 或 [Cargo 声明](https://github.com/SunDoge/anvix/blob/main/sdk.d.ts)。项目 tsconfig 和同名声明文件不会覆盖检查策略。开启 strict、索引访问检查、精确可选属性和声明文件检查。显式 any 和类型断言仍遵循 TypeScript 语义。QuickJS 可加载编译产生的模块和锁定的 npm 代码。所有选中包及其依赖都通过分析后才调度动作。Anvix 在进程内调用 tsrs，虚拟文件系统只包含本包构建脚本、内置配置、SDK、声明的 npm 类型和标准库。编译器直接把 ESM 交给 QuickJS，并按输入、编译选项、SDK 和 CLI 指纹将模块集合持久化到本地缓存。QuickJS 在每次分析时执行 ESM。

构建脚本默认使用 ES2022 标准库。CLI 按文件压缩内置的 TypeScript 声明，首次读取时解压，后续检查可在同一进程中复用。只使用内置 SDK 时，类型检查无需联网。独立运行 `anvix tsrs --` 时仍可通过 `--lib` 选择 DOM 或 WebWorker 等声明。

## 文件级增量类型检查

每次编译成功后，Anvix 把 tsrs 的 `.tsbuildinfo` 和这次生成的 ESM 一起保存。整个包命中缓存时直接加载模块。修改某个脚本后，tsrs 会根据内容、导入关系和类型签名重新检查受影响的文件，复用其余文件的语义诊断和未变的输出。修改全局声明可能让整个包重查。工作区增删或移动文件时会重新分析并展开 glob。

daemon、watch 和独立 CLI 进程共享工作区缓存。类型错误不会覆盖上次成功的状态。缓存损坏且无法恢复时会完整检查。输入文件列表、SDK、编译选项或 CLI 变化时，只能复用与这些条件一致的缓存。`anvix clean` 会清除增量状态。

`anvix trace show` 显示本次检查和复用的文件数，包含规则 SDK，排除内置标准库。`anvix trace json` 中的 `ts-check` 事件按文件标记 `checked` 或 `reused`。这些事件标注诊断复用情况，耗时看 `frontend`。整个包命中时不会生成文件级事件。

## 拆分项目规则

把自定义规则放在当前包的 `rules/` 下，每个模块导出自己提供的函数。例如，可以把编译选项和目标声明一起封装。

```ts title="rules/native.ts"
import { binary as ccBinary } from "anvix/cc";

export function nativeApp(name: string, srcs: readonly string[]) {
  return ccBinary({ name, srcs, flags: ["-Wall"] });
}
```

```ts title="BUILD.ts"
import { nativeApp } from "./rules/native.ts";

const app = nativeApp("hello", ["main.cpp"]);
```

CLI 内置 `sdk/modules/` 中的 TypeScript 模块。项目自定义规则放在 `rules/` 中。修改生成的编辑器文件不会影响构建。

## 测试构建规则

在每个包中显式声明测试文件。CLI 检查 `rules/` 下的所有 TypeScript 文件，运行 `anvix test` 时只执行选中的测试入口。设置 `manual: true` 后需要显式指定目标。测试使用内置 QuickJS，无需安装 Bun 或 Node.js。

```ts title="BUILD.ts"
import { glob } from "anvix/core";
import { ruleTest } from "anvix/test";

ruleTest({ name: "rules", srcs: glob(["rules/**/*.test.ts"]) });
```

```ts title="rules/archive.test.ts"
import { archive } from "anvix/package";
import { describe, expect, test } from "anvix/test";
import { analyze } from "anvix/testing";

describe("archive", () => {
  test.each([
    ["x86_64-pc-windows-msvc", "zip"],
    ["aarch64-apple-darwin", "tar.gz"],
  ])("%s format", (target, extension) => {
    const graph = analyze({
      target,
      build: () => archive({ name: "app", files: { "bin/app": "app" } }),
    });
    expect(graph.targets).toHaveLength(1);
    expect(graph.outputs).toContain(`app-${target}.${extension}`);
  });
});
```

```sh
anvix test :rules
anvix test //... -t windows
anvix test :rules --watch
anvix test :rules --coverage
```

`analyze(build)` 收集同步回调生成的规则声明。传入 `{ target, build }` 可临时切换目标平台。请在回调或规则实现内部读取 `target`，模块初始化时已经计算出的值不会随之改变。返回值包含 Rust 求解依赖图之前的声明和显式输出路径，不执行构建动作。

每个文件使用独立的虚拟机，多个文件共用线程池。文件内按注册顺序执行，测试函数可以返回 Promise。支持 `test.skip`、`test.todo`、`describe.each`、`beforeAll`、`beforeEach`、`afterEach` 和 `afterAll`。用 `mock(fn)` 记录调用，用 `spyOn(object, "method")` 包装方法，使用后调用返回对象的 `mockRestore()` 恢复原方法。

- `-t` 用正则表达式匹配包含分组名的完整用例名称，并跳过其他类型的测试目标。
- `--coverage` 汇总规则函数的调用覆盖率，排除测试入口和 SDK。
- `expect(value).toMatchSnapshot()` 对比 JSON 数据。用 `anvix test :rules -u` 在 `__snapshots__/rules/` 下创建或更新选中的快照，提交前请审阅差异。
- CLI 复用通过类型检查的 ESM，每次运行都会重新执行用例。
