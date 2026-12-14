---
title: 系统工具链
---

```sh
./anvix toolchains
./anvix toolchains --json
./anvix test :toolchains
```

前两个命令探测当前目录和 PATH 下可用的工具，返回名称、执行路径和版本。通过 mise shim 调用时显示 shim 路径和实际命令报告的版本。未激活或版本探测失败的工具会被跳过。tsrs 条目显示内嵌的 TypeScript 版本和当前 CLI 路径。Anvix 不修改全局配置，不自动安装这些 SDK。最后一条命令运行依赖本机 SDK 的集成测试，包含 .NET 10、JDK、Go、Zig、Dart 和多个脚本运行时。

已有 BUILD.ts 或 build.ts 时优先使用项目声明。没有构建脚本时，先检查 Cargo.toml、pyproject.toml，再按下表顺序识别常用布局。下表的自动规则和 `anvix init` 生成的构建脚本都经过 tsrs 严格类型检查。使用 `anvix query` 查看目标，`anvix plan` 查看具体命令。混合项目可以直接在 BUILD.ts 中组合规则。

| 工具链 | 自动识别和默认行为 | BUILD.ts 规则 |
|---|---|---|
| Go | go.mod，使用 go list 查找 main 包，根程序为 :app，cmd/server 为 :cmd.server，测试运行 go test ./... | go_binary、go_test |
| Zig | build.zig 使用 zig build、zig build run 和 zig build test，后两者需要项目定义对应步骤。也可直接使用 main.zig 或 src/main.zig | zig_binary、zig_test |
| Dart | pubspec.yaml 或 main.dart，编译 bin/*.dart 和 main.dart，有 test/ 时启用测试 | dart_binary、dart_test |
| .NET | 根目录的 .csproj、.fsproj、.vbproj 文件，分别调用 dotnet build、run、test。运行需要可执行项目 | dotnet_binary、dotnet_test |
| Java | Main.java 或 src/Main.java，默认入口为无包名的 Main | java_binary 支持完整类名 |
| Node、Bun、Deno | deno.json 的 tasks 或 package.json 的 scripts，映射 build、start、test。根据 packageManager 或锁文件选择 npm、pnpm、Bun | package_script、script_run、script_test |
| Protobuf | buf.yaml 生成镜像并提供 lint 测试 | proto_descriptor 调用 protoc 生成描述符 |
| 单文件脚本 | main.ts、main.py、main.pl、main.tcl、main.sh 依次使用 Node、Python 3、Perl、Tcl、Bash | script_run、script_test |
| C/C++ | 使用已有 cc 规则，默认 GCC，可设置 clang: true 同时切换编译器和链接驱动 | cc_binary、cc_library、cc_shared、cc_test |

例如，在同一工作区编译 Go 命令、Java 程序和 C++ 程序，并用 Bun 测试 Go 的产物。

```ts
const server = go_binary({name: "server", pkg: "./cmd/server"});
go_test({name: "go.test"});
java_binary({name: "client", mainClass: "app.Main", srcs: glob(["client/**/*.java"])});
cc_binary({name: "native", clang: true, srcs: ["native.cpp"]});
script_test({name: "integration", runtime: "bun", entry: "tests/client.ts", args: [server]});
```

- 外部编译器自行追踪其依赖。每次构建都会调用 `tool_build` 的工具，声明 out 时将主文件和同目录的配套文件按内容存入缓存，并返回可供下游使用的 Artifact。Java 的 .class 和 .NET 的 .dll 由对应运行时启动。dotnet_binary 在程序集名称与项目文件名不一致时可指定 assembly。
- 无 out 的任务由外部工具管理输出，build 会打印工作目录。这类任务和 command_run 都不能作为产物依赖。command_run、script_run 支持在 `--` 后追加参数。脚本入口运行时的类型检查由项目自行配置。
- 普通包管理器脚本假定依赖已安装。自动发现只识别表中约定的文件和脚本，不解析 Gradle、Maven 或整个前端 monorepo 的依赖图。
