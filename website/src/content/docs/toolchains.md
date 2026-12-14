---
title: 系统工具链
---

```sh
./anvix toolchains
./anvix toolchains --json
./anvix test :toolchains
```

前两个命令探测当前目录和 PATH 下可用的工具，返回名称、执行路径和版本。通过 mise shim 调用时显示 shim 路径和实际命令报告的版本。未激活或版本探测失败的工具会被跳过。tsrs 条目显示内嵌的 TypeScript 版本和当前 CLI 路径。探测命令不会安装工具。最后一条命令运行依赖本机 SDK 的集成测试，包含 .NET 10、JDK、Go、Zig、Dart 和多个脚本运行时。

## 按项目固定版本

在项目根目录的 `WORKSPACE.ts` 声明工具链。`anvix/*` 模块内嵌在 CLI 中，使用 ESM 导入，接受严格类型检查。运行 [anvix tsconfig](/editor/) 让编辑器识别模块，无需安装 npm 包。

```ts
import { bun } from "anvix/bun";
import { rust } from "anvix/rust";
import { rustup } from "anvix/rustup";

workspace({ name: "anvix", members: ["website", "benchmarks"] });
bun.toolchain({ version: "1.4.5" });
rust.toolchain({
  channel: "nightly",
  date: "2026-10-15",
  provider: rustup({
    profile: "minimal",
    components: ["rustfmt", "clippy"],
    targets: ["aarch64-unknown-linux-gnu"],
  }),
});
```

各提供程序导出自己的配置类型。可用 `import type { RustupOptions } from "anvix/rustup"`，再用 `satisfies RustupOptions` 检查共享变量。组件、目标平台和安装配置只在 `rustup()` 中填写。

用 `anvix plan //website:build` 查看声明和任务依赖。只在可信项目运行构建。工具按需解析，读取 Cargo 或 Go 元数据时也可能触发安装。只构建 Rust 时无需 Bun。未声明的工具继续沿用 PATH。

- Rust 默认通过 rustup 安装。可选 `version: "1.90.0"` 或 `channel`。只有 nightly 和 beta 接受日期。缺少的组件和交叉目标会自动添加，Anvix 只给子进程设置 `RUSTUP_TOOLCHAIN`。
- Bun、Go 和 Python 默认通过 mise 安装。提供程序本身需在 PATH 中。使用 `import { mise } from "anvix/mise"` 和 `mise({package: "..."})` 可以单独指定安装包名。使用 mise 时，Bun 支持三段版本号和 canary，Go 支持两段或三段版本号。两者使用 system 或 archive 时需要三段版本号。
- 从 `anvix/system` 导入 `system` 可选用本机已有命令，支持 `system({path: "/absolute/path/to/tool"})`。Anvix 检查工具报告的版本，不进行安装。

```ts
import { go } from "anvix/go";
import { system } from "anvix/system";

workspace({ name: "server" });
go.toolchain({ version: "1.26.0", provider: system() });
```

## 复用 Bazel 工具链分发信息

以下独立示例只需要预编译的 Anvix、受支持的宿主系统和首次下载所需的网络。把这段代码写入 `WORKSPACE.ts`。

```ts
import { python } from "anvix/python";
import { yq } from "anvix/yq";
import { bazel } from "anvix/providers/bazel";

workspace({ name: "demo" });
python.toolchain({ version: "3.13.2", provider: bazel.pythonStandalone() });
yq.toolchain({ version: "4.45.2", provider: bazel.yq() });
```

在同一目录创建 `BUILD.ts`。

```ts
command_run({ name: "python", tool: "python3", args: ["--version"] });
command_run({ name: "yq", tool: "yq", args: ["--version"] });
```

```sh
anvix run :python
anvix run :yq
ANVIX_OFFLINE=1 ANVIX_LOCKED=1 anvix run :python
```

Anvix 校验固定版本的 [rules_python 1.6.3](https://github.com/bazel-contrib/rules_python/blob/1.6.3/python/versions.bzl) 和 [bazel-lib 2.22.5](https://github.com/aspect-build/bazel-lib/blob/v2.22.5/lib/private/yq_toolchain.bzl) 元数据，仅读取版本表中的字面量字典。可用版本和平台以这两个快照为限。Python 使用独立发行包的 SHA-256，yq 使用 SHA-384。整个过程无需 Bazel，也不会执行第三方 Starlark 代码。`python.toolchain()` 同时匹配 `python` 和 `python3`。

## 自定义预编译包

`archive()` 接受一组镜像地址、归档中的可执行文件路径，以及 `sha256`、`blake3` 或 `integrity`（`sha384-...`）中的一种。下面的示例需要替换地址和 64 位十六进制摘要。

```ts
import { archive } from "anvix/providers/archive";

workspace({ name: "protocols" });
const protoc = archive({
  urls: ["https://example.org/protoc.zip"],
  sha256: "<replace with verified SHA-256>",
  executable: "bin/protoc",
});
protoc.toolchain({ name: "protoc", version: "30.2" });
```

通用工具可用 `mise().toolchain({name, version})`、`system().toolchain({name, version})` 或上面的归档方式注册。内置语言使用各自的模块。

支持 HTTPS、HTTP 和本地 file URL。根据首个地址的扩展名识别 ZIP、tar、tar.gz 或单文件，也可显式指定 `format`。下载后先校验再解包。拒绝越界路径和 ZIP 符号链接。tar 内指向归档内文件的链接会复制成普通文件。原始下载缓存在 `.anvix/downloads`。`ANVIX_OFFLINE=1` 禁止内置下载器访问网络，外部 mise、rustup 和包管理器仍有各自的网络设置。

## 锁定解析结果

首次解析工具时，Anvix 在根目录自动生成 `anvix.lock`，按宿主平台记录版本、声明摘要和可执行文件的 BLAKE3。建议将它纳入版本控制。同一声明下可执行文件发生变化时会报错，先核实来源，再删除对应条目并重新解析。修改声明会更新对应记录。设置 `ANVIX_LOCKED=1` 可禁止新增或更新条目。锁定范围不含系统动态库和 SDK 中的每个文件。归档本身由下载摘要校验。

## 自动识别项目

已有 BUILD.ts 或 build.ts 时优先使用项目声明。没有构建脚本时，先检查 Cargo.toml、pyproject.toml，再按下表顺序识别常用布局。下表的自动规则和 `anvix init` 生成的构建脚本都经过 tsrs 严格类型检查。使用 `anvix query` 查看目标，`anvix plan` 查看具体命令。混合项目可以直接在 BUILD.ts 中组合规则。

| 工具链          | 自动识别和默认行为                                                                                                           | BUILD.ts 规则                             |
| --------------- | ---------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------- |
| Go              | go.mod，使用 go list 查找 main 包，根程序为 :app，cmd/server 为 :cmd.server，测试运行 go test ./...                          | go_binary、go_test                        |
| Zig             | build.zig 使用 zig build、zig build run 和 zig build test，后两者需要项目定义对应步骤。也可直接使用 main.zig 或 src/main.zig | zig_binary、zig_test                      |
| Dart            | pubspec.yaml 或 main.dart，编译 bin/*.dart 和 main.dart，有 test/ 时启用测试                                                 | dart_binary、dart_test                    |
| .NET            | 根目录的 .csproj、.fsproj、.vbproj 文件，分别调用 dotnet build、run、test。运行需要可执行项目                                | dotnet_binary、dotnet_test                |
| Java            | Main.java 或 src/Main.java，默认入口为无包名的 Main                                                                          | java_binary 支持完整类名                  |
| Node、Bun、Deno | deno.json 的 tasks 或 package.json 的 scripts，映射 build、start、test。根据 packageManager 或锁文件选择 npm、pnpm、Bun      | package_script、script_run、script_test   |
| Protobuf        | buf.yaml 生成镜像并提供 lint 测试                                                                                            | proto_descriptor 调用 protoc 生成描述符   |
| 单文件脚本      | main.ts、main.py、main.pl、main.tcl、main.sh 依次使用 Node、Python 3、Perl、Tcl、Bash                                        | script_run、script_test                   |
| C/C++           | 使用已有 cc 规则，默认 GCC，可设置 clang: true 同时切换编译器和链接驱动                                                      | cc_binary、cc_library、cc_shared、cc_test |

例如，在同一工作区编译 Go 命令、Java 程序和 C++ 程序，并用 Bun 测试 Go 的产物。

```ts
const server = go_binary({ name: "server", pkg: "./cmd/server" });
go_test({ name: "go.test" });
java_binary({ name: "client", mainClass: "app.Main", srcs: glob(["client/**/*.java"]) });
cc_binary({ name: "native", clang: true, srcs: ["native.cpp"] });
script_test({ name: "integration", runtime: "bun", entry: "tests/client.ts", args: [server] });
```

- 外部编译器自行追踪其依赖。每次构建都会调用 `tool_build` 的工具，声明 out 时将主文件和同目录的配套文件按内容存入缓存，并返回可供下游使用的 Artifact。Java 的 .class 和 .NET 的 .dll 由对应运行时启动。dotnet_binary 在程序集名称与项目文件名不一致时可指定 assembly。
- 无 out 的任务由外部工具管理输出，build 会打印工作目录。这类任务和 command_run 都不能作为产物依赖。command_run、script_run 支持在 `--` 后追加参数。脚本入口运行时的类型检查由项目自行配置。
- 普通包管理器脚本假定依赖已安装。自动发现只识别表中约定的文件和脚本，不解析 Gradle、Maven 或整个前端 monorepo 的依赖图。
