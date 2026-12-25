---
title: 目标、标签与规则
---

## 如何引用目标

标签由包路径和目标名组成。每个包使用 `BUILD.ts` 或 `BUILD.tyl`。在工作区根目录执行命令时，可以使用以下写法。

| 标签             | 选择范围                                |
| ---------------- | --------------------------------------- |
| `:hello`         | 根包中的 `hello`，完整写法为 `//:hello` |
| `//lib:greeting` | `lib/BUILD.ts` 声明的 `greeting`        |
| `//lib:all`      | `lib` 包内所有符合当前命令的目标        |
| `//lib/...`      | `lib` 包及其子包                        |
| `//...`          | 整个工作区                              |

命令默认使用当前工作区，也可以在命令后指定工程目录。程序实参放在 `--` 后面。例如 `anvix run examples/graph :hello -- world`。根目标可以省略冒号，遇到同名目录时请保留冒号。

递归扫描会跳过隐藏目录、`node_modules`、`target` 和有 `.anvixroot` 标记的嵌套工作区。

`//lib/...` 递归选择 `lib` 及其子目录中有 `BUILD.ts` 或 `BUILD.tyl` 的包。可用于 `build`、`test`、`check` 和 [依赖查询](/cli/#查询依赖关系)。扫描不会跟随符号链接。选择范围限定入口目标，构建仍会加载这些目标依赖的其他包。

## 使用 Tyle 构建

每个包可以单独使用一份 `BUILD.tyl`。Anvix 提供类型声明，检查公开入口的签名，然后在有执行预算的 VM 中调用入口，仅开放限定的只读宿主函数。返回的规则进入与 TypeScript 相同的构建图，两种语言可以通过标签互相引用。同一个包可同时保留两种构建文件，默认选择 `BUILD.ts`。设置 `ANVIX_FRONTEND=tyle` 可选择 `BUILD.tyl`，也可以用 `ANVIX_FRONTEND=ts` 显式选择 TypeScript。只有一种构建文件的包始终使用该文件。每次只检查并执行选中的入口，出错时直接停止。

```rust
import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let info = core::Rule::WriteFile {
        name: "info",
        out: "target.txt",
        content: ctx.target,
    };
    return Vec<core::Rule>(info, core::Rule::Alias { name: "default", actual: ":info" });
}
```

```sh
anvix tyle sdk
anvix tyle check BUILD.tyl
anvix tyle fmt --check BUILD.tyl WORKSPACE.tyl
anvix tyle fmt BUILD.tyl
anvix check
anvix build :default
```

上下文包含 `package`、`host`、`target`、`host_os`、`target_os`、`target_arch`、`target_abi`、`target_env_key`、`cross`、`release` 和 `zig`。第一条检查命令只验证文件和入口签名，第二条会求值并校验构建图。VM 只声明动作。工具执行时仍拥有当前用户的权限，构建前请审查脚本。

工作区 Provider 和规则构造函数见 [Tyle SDK 指南](/tyle/)。用 `anvix tyle sdk` 查看字段。将编辑器的语言服务器命令设为 `anvix tyle lsp`，从工作区根目录通过标准输入输出启动。内嵌服务器自动为 `BUILD.tyl`、`WORKSPACE.tyl` 和导入的规则模块加载 SDK，无需另装 Tyle 或配置初始化参数。使用独立的 `tyle lsp` 时，仍可将 `anvix tyle sdk --lsp` 的输出作为 `initializationOptions`。

`anvix tyle fmt` 原地格式化文件。传入目录时只处理当前层的 `.tyl` 文件，省略路径时使用当前目录。`--check` 只打印需要格式化的文件路径，有差异时以状态码 1 退出，不修改文件。

[完整示例](https://github.com/SunDoge/anvix/blob/main/examples/tyle/BUILD.tyl) 用 `cp` 和 `cmp` 演示依赖、打包和测试。

### 导入本地规则模块

在 `BUILD.tyl` 写 `import "local/rules/messages";`，即可加载同级 `rules/messages/` 目录内的直接子文件 `.tyl`。默认绑定路径末段，可用 `messages::greeting()` 调用。末段无法用作标识符或出现重名时，写成 `import "local/rules/messages" as greetings;`。在被导入的模块里，`local` 仍指 `BUILD.tyl` 所在目录。双轨项目可以把 Tyle 模块放在独立的 `build_rules/` 目录。

```text
import "anvix/core";
// rules/messages/value.tyl

pub fn greeting() -> core::Rule {
    core::Rule::WriteFile { name: "greeting", out: "hello.txt", content: "hello" }
}
```

```text
import "anvix/core";
// BUILD.tyl
import "local/rules/messages";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    Vec<core::Rule>(messages::greeting())
}
```

Anvix 会跟踪本地导入读取的文件和目录。修改、添加或删除模块文件会使缓存的构建图失效。模块目录和源文件必须是构建包内的实际路径。模块用 `import "anvix/core";` 引用类型化构建 SDK。用 `anvix tyle check BUILD.tyl` 检查完整模块图。语言服务器读取模块图和未保存的编辑内容，可诊断被导入模块，并为 `messages::greeting` 这类限定成员提供补全和定义跳转。

### 用类型化产物连接规则

构造函数提供默认选项。声明一个产物后，返回它的 `rule` 以注册目标，用 `artifact` 引用它的输出。 需要字符串标签时，用 `core::artifact_label(value)`。命令参数中的 `core::input()` 会把产物加入依赖，`core::output_arg()` 指向当前规则的输出。

```text
import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let data = core::write_file(name: "data", out: "data.txt", content: "hello");
    let copy = core::gen_rule(name: "copy", tool: "cp", out: "copy.txt", args: Vec<core::Arg>(core::input(data.artifact), core::output_arg()));
    Vec<core::Rule>(data.rule, copy.rule)
}
```

Tyle 0.2 支持类型化的可选参数默认值，动态集合使用 `Vec<T>`。可以通过具名参数和推断结构体字面量直接覆盖指定字段：

```text
import "anvix/core";
import "anvix/rust";
let copy = core::gen_rule(name: "copy", tool: "cp", out: "copy.txt", args: [core::arg("{src:0}"), core::output_arg()],
    options: .{ inputs: .{ sources: ["input.txt"] } });
let app = rust::binary(.{ name: "app", locked: true });
```

已有的 `core::gen_rule_with`、`rust::binary`、`package::archive_tree_with` 构造器仍可按需覆盖默认值。`core::paths_env` 用类型化产物生成库搜索路径，增删或调整依赖时无需手工维护参数序号。在编辑器中可补全 SDK 构造函数、`Arg::…` 枚举成员和构造器链上的选项方法。

### 构建和打包 Linux 应用

用 `GenRule.env` 和 `GenRule.publish` 声明原生 SDK 的环境和发布目录。把生成目标放入 `RustBinary.deps`，需要按 Cargo 依赖信息判断是否重建时使用 `CargoFreshness::DepInfo`。同一个 `ZigLinuxToolchain` 可通过 `zig_autotools(toolchain)` 配置 C/C++ 命令，并通过 `CargoBuilder::ZigToolchain` 配置 Cargo。

用 `LinuxApp` 声明要随包分发的动态库、系统库和排除项。重定位动态库时可指定固定的 `patchelf` 目标，也可以用 `max_glibc` 校验兼容版本。把生成的目录作为 `Archive` 和 `Deb` 的输入。`Archive.prefix` 为归档增加外层目录，`tree_prefix` 设置输入目录在包中的位置。

### 并行维护两套构建规则

Anvix 的[根目录目标](https://github.com/SunDoge/anvix/blob/main/BUILD.tyl)和[发布规则](https://github.com/SunDoge/anvix/blob/main/release/BUILD.tyl)都有双语言实现，共用 `//:dist` 和 `//release:archive` 等标签。仓库启动脚本和 CI 默认使用 Tyle。CI 会比较五个发布平台的构建计划。

```sh
./anvix check
./anvix test :rules
./anvix build :anvix
ANVIX_FRONTEND=ts ./anvix check
ANVIX_FRONTEND=ts ./anvix test :rules
```

用 `Rule::RustBinary` 显式选择 Cargo 或 Zigbuild，并传入任务级环境变量。`Rule::ManualTest` 只在指定目标时运行。返回 `Rule::RuleTest { name: "rules" }` 可以执行当前文件中带 `#[test]` 的无参数函数，每个函数返回 `bool`，在独立 VM 中执行。用 `-t` 按名称筛选。覆盖率统计目前仅支持 TypeScript。

设置 `ANVIX_FRONTEND=tyle ANVIX_TYLE_PROFILE=1` 可将原生 profiler 的统计写入构建 trace。`anvix trace show` 会显示 VM 和绑定耗时，以及堆扩容的次数、字节数与耗时。用 `anvix trace json` 读取原始计数。Profiler 默认关闭，开启时需要启用 trace 记录。

批量生成规则时，使用 `(0..count).map(make_rule).collect()` 按顺序构造 `Vec<core::Rule>`。循环反复调用 `push` 会为每次追加复制数组前缀。

归档格式可选 `ArchiveFormat::TarGz`、`TarXz` 或 `Zip`。每个 `ArchiveFile` 把源文件或目标标签映射到包内相对路径。只打包指定文件时，设置 `tree: Option<str>::None`。设置 `Option<str>::Some(label)` 会额外收集生成的标记文件所在目录中的其他文件。若可执行文件本身就是标记文件，需要单独将它列入 `files`。

更新任一实现时，保持公开标签一致，并对比各平台的 `anvix plan` 和归档内容。

## 运行仓库中的示例

在 Anvix 源码仓库根目录执行以下命令。

```sh
./anvix check examples/graph
./anvix query examples/graph //...
./anvix build examples/graph :hello
./anvix run examples/graph --debug :demo
./anvix test examples/graph //...
./anvix watch examples/graph :hello
```

`run` 应打印 `Hello from Anvix`。在 `watch` 运行时修改 examples/graph/lib/message.txt 可观察生成、编译、归档和重新链接。用 Ctrl-C 退出。

- `check` 默认递归检查工作区。`query` 列出所选目标及传递依赖，`plan` 输出 JSON 图。这三个命令不执行项目构建动作。重复目标、未知引用和依赖环会报错。
- 从 `anvix/cargo` 导入 `workspace` 来加载 Cargo 工作区，或导入 `binary`、`library`、`test` 单独声明目标。详见[接入 Cargo 项目](/cargo/)。
- `genRule` 在包目录运行工具，每个 `args` 元素是独立参数。可使用 `{src:0}`、`{dep:0}`、`{out}`、`{dir}`、`{profile}` 引用输入、依赖产物、输出文件、动作目录及 Cargo 配置名。示例见 [lib/BUILD.ts](https://github.com/SunDoge/anvix/blob/main/examples/graph/lib/BUILD.ts)。
- `commandTest` 支持将产物用作工具或参数，在依赖成功后执行，退出码非零时失败。设置 `manual: true` 后仅在显式选择时执行。
- 使用 [规则 SDK](https://github.com/SunDoge/anvix/blob/main/sdk/modules/core.ts) 的 `rule<Options, Info>` 定义自定义规则。每次 `ctx.actions.run` 生成一个有独立缓存的目标。默认使用调用方的目标名，中间动作须指定不同名称。返回的 Provider 可以携带类型化元数据和 Artifact，作为其他规则的依赖。跨包仍用标签引用主产物。见 [发行包规则](https://github.com/SunDoge/anvix/blob/main/rules/distribution.ts)。

## 共享源文件与构建入口

下面是 [examples/graph](https://github.com/SunDoge/anvix/blob/main/examples/graph/BUILD.ts) 中的构建入口。运行 `anvix run examples/graph --debug :demo` 会通过别名找到 `hello`，并用 `-Wall` 编译它。

```ts
import { alias, fileGroup } from "anvix/core";
import { configSetting, select } from "anvix/config";
import { binary as ccBinary } from "anvix/cc";
const debug = configSetting({ name: "debug", values: { profile: "debug" } });
const sources = fileGroup({ name: "sources", srcs: ["hello.cpp"] });
const hello = ccBinary({
  name: "hello",
  srcs: [sources],
  flags: select({ [debug]: ["-Wall"], "//conditions:default": [] }),
  deps: ["//lib:greeting"],
});
alias({ name: "demo", actual: hello });
```

`fileGroup` 可以混合使用包内路径、`glob()` 结果、生成文件和其他文件组。放进 `srcs` 或 C/C++ 的 `hdrs` 时，Anvix 按声明顺序展开、去重，并保留每个文件所属的目录。跨包时可直接写 `srcs: ["//assets:icons"]`。

在动作的 `args` 中，单独一个 `"{srcs}"` 会为展开后的每个文件传入一个参数，路径里有空格也适用。`{src:0}` 指第一个文件。显式构建文件组或通过 `deps` 引用它会得到 `files.json` 清单。

文件占位符按运行工具的主机展开。Windows 上的 `/DICON={src:3}` 可展开为 `/DICON=packaging\icons\app.ico`，Linux 上交叉打包 Windows 应用时仍使用 `/`。参数中的其他文字、URL 和脚本正文保持原样。

`alias` 的 `actual` 接受目标对象或标签。查询图会保留别名，构建时复用实际目标的产物。可以显式对别名执行 `build`、`run` 或 `test`，具体取决于实际目标的类型。批量构建和测试会跳过别名。

## 限制跨包访问

在包的 `BUILD.ts` 开头设置默认可见性。它只影响后续声明，每个目标都能单独覆盖。未指定时默认公开，同包的目标始终可以相互引用。

```ts
import { alias, packageDefaults, fileGroup, glob } from "anvix/core";
packageDefaults({ visibility: ["//visibility:private"] });
const internal = fileGroup({ name: "internal", srcs: glob(["*.h"]) });
alias({
  name: "headers",
  actual: internal,
  visibility: ["//:__pkg__", "//apps:__subpackages__"],
});
```

根包、`apps` 包及其子包可以引用这个包的 `headers`，但不能直接引用 `internal`。每条直接引用都要通过检查，包括工具和跨包条件。`//visibility:public` 和 `//visibility:private` 必须单独使用。

## 按构建配置选择属性

`configSetting` 的 `values` 至少要有一个条件，所有字段都匹配才生效。

- `os`、`arch` 和 `abi` 默认来自宿主机，指定 `--target` 时从目标三元组解析。构建宿主工具时仍使用宿主配置。
- `target` 匹配显式指定的完整三元组。`cross` 表示是否指定了 `--target`，`zig` 表示是否启用了 Zig。
- `profile` 默认为 `"release"`，传入 `--debug` 时为 `"debug"`。

同包条件要在 `select` 前声明。也可以在 `platforms/BUILD.ts` 中声明共享条件，然后在其他包使用完整标签。

```ts
import { configSetting } from "anvix/config";
// platforms/BUILD.ts
configSetting({ name: "linux", values: { os: "linux" } });
configSetting({ name: "linux_arm", values: { os: "linux", arch: "aarch64" } });
```

```ts
import { select } from "anvix/config";
import { binary as ccBinary } from "anvix/cc";
// app/BUILD.ts
const platform = select({
  "//platforms:linux": "linux.cpp",
  "//platforms:linux_arm": "linux_arm.cpp",
  "//conditions:default": "portable.cpp",
});
ccBinary({ name: "app", srcs: ["main.cpp", platform] });
```

在 Linux AArch64 上，两个条件都匹配，包含全部 Linux 条件并额外限定架构的分支优先。同等优先级的匹配若给出不同结果，分析会报错。没有匹配时使用 `//conditions:default`，缺少默认值则报错。所有分支都经过 TypeScript 类型检查，只有选中的值会传给规则。跨包条件不能循环引用，当前最多同时加载八层包。
