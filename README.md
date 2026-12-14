# Anvix

Anvix 是一个以 Linux 为主要平台的本地构建系统。macOS 和 Windows CLI 目前处于实验阶段。用 TypeScript 声明目标，tsrs 做解析、严格类型检查和 ESM 编译，QuickJS 执行声明，Buck2 DICE 计算依赖并调度独立动作。Rust 项目可以直接使用 Cargo，也可以用 `build.ts` 扩展单二进制项目。

[快速开始](website/src/content/docs/start.md) · [构建规则](website/src/content/docs/targets.md) · [编辑器配置](website/src/content/docs/editor.md) · [文档站开发](#开发文档站)

## 用 mise 安装

[GitHub Releases](https://github.com/SunDoge/anvix/releases) 中的 v0.1.0 仅提供 Linux x86_64 GNU 预编译包，包含原生 tsrs 和 TypeScript 标准库，需要 glibc 2.35 或更高版本及 libgcc_s。后续多平台版本可按系统和架构选择压缩包，具体以该版本的附件为准。

```sh
mise use -g github:SunDoge/anvix@0.1.0
anvix --version
```

若使用 `@latest`，mise 的 `minimum_release_age` 设置可能会暂时过滤新版本。项目内固定版本可用 `mise use github:SunDoge/anvix@0.1.0`。手动安装 v0.1.0 时需保留相邻的 `libexec`。当前源码已把 tsrs 和标准库嵌入 `anvix`，只需将可执行文件放入 PATH。构建项目还需安装项目使用的工具链。

## 编辑器配置

运行 `anvix tsconfig` 为各包生成 TypeScript 项目，启用规则补全和定义跳转。已有自定义配置时，参见[编辑器指南](website/src/content/docs/editor.md)。

## 开发文档站

默认的 `./anvix build` 也会构建文档站，首次运行前请安装下面的依赖。只构建 CLI 可用 `./anvix build :anvix`。

文档使用 Bun 工作区和 Astro Starlight，内容在 `website/src/content/docs/`。准备好 Bun 和 Node.js 后，在仓库根目录运行以下命令。

```sh
bun install --frozen-lockfile
./anvix run //website:dev
```

开发服务器支持热更新。停止服务器后，用以下命令检查并构建静态站点。

```sh
./anvix test //website:check
./anvix build //website:build
```

根目录的 `BUILD.ts` 用 `js_workspace` 声明站点任务。构建依赖 Astro 和 TypeScript 检查，产物写入 `website/dist/`。在 `website/` 下运行 `bun run preview` 可预览静态站点和搜索功能。

## 用 Anvix 开发 Anvix

Rust 代码使用 Cargo workspace。根包 `anvix` 负责 CLI、构建图和调度。`crates/anvix-typescript` 负责 tsrs 类型检查和增量编译，`crates/anvix-runtime` 提供内置 SDK、文件匹配和 QuickJS 执行环境。`crates/anvix-platform` 封装文件指纹、复制、目录发布、Linux 文件事件和服务进程管理。三个内部库随 CLI 一起交付。可以用 `cargo test --workspace --locked` 测试全部成员，或用 `cargo test -p anvix-runtime` 单独测试一个库。

在 Linux x86_64 glibc 上准备 rustup、GCC/G++、binutils、GNU Make 和 GNU sed。首次启动需要网络或已有依赖缓存。在仓库根目录运行：

```sh
./anvix check
./anvix query
./anvix plan :dist
./anvix build :anvix
./anvix run :anvix -- --version
./anvix test
./anvix test :fmt :lint
```

[根构建文件](BUILD.ts) 管理本仓库。启动脚本在缺少 `target/release/anvix` 时调用 Cargo 编译第一份 CLI，构建 Anvix 本身无需 npm。之后开发时运行 `./anvix build :anvix` 更新 CLI。修改内置 SDK 或编译器接口导致旧 CLI 无法解析新的 BUILD.ts 时，可以用 `ANVIX_BOOTSTRAP=1 ./anvix build :anvix` 强制引导。

| 目标 | 执行内容 |
| --- | --- |
| `:anvix` | 调用 cargo build --locked，读取 Cargo 的 JSON 产物消息，保存当前二进制的独立快照 |
| `:dist` | 生成单文件 CLI、Anvix 许可证及 tsrs 许可和声明文件，输出路径见 `//:dist` 行 |
| `//release:archive` | 用 GNU tar 将 :dist 打包成可由 mise 安装的 Linux x86_64 压缩包 |
| `:tests` | 执行整个 Cargo 工作区的单元、集成和文档测试 |
| `:selfhost` | 让刚生成的 CLI 再次构建自身 |
| `:dist_check` | 用打包的 CLI 在清空环境变量、PATH 不可用时检查示例 |
| `:graph_example` | 用新 CLI 构建并测试跨包 C++ 示例 |
| `:cross` | 手动验证 Linux ARM64 产物，需 stable Rust 的 aarch64-unknown-linux-gnu 标准库、cargo-zigbuild、Zig、Go 和 readelf |
| `:fmt`、`:lint` | 手动运行 rustfmt、Clippy，需安装对应 rustup 组件 |
| `:smoke`、`:smoke_full` | 手动使用本次产物回归测试播放器，完整版还覆盖 Vulkan 和 .NET |

`build` 默认生成 CLI 和发行包。`test` 默认运行非手动的四个测试目标。Cargo 负责 Rust crate、宏、build.rs 和增量编译。即使 Anvix 缓存命中，也会先请 Cargo 判断二进制是否需要更新。测试结果不缓存。

## CLI 帮助和自动补全

Anvix 使用 usage-rs 从同一份声明生成命令行解析、帮助和补全。把 `anvix` 可执行文件放入 PATH，然后选择当前 shell 的安装命令。补全直接调用 Anvix，无需单独安装 usage。

```sh
anvix help build
anvix completion fish --install
anvix completion bash --install
anvix completion zsh --install
```

安装命令会显示文件位置和加载提示。Bash 需要启用 bash-completion。省略 `--install` 可将脚本打印到标准输出。运行 `anvix completion --help` 查看支持的 shell，或用 `anvix __usage_spec__` 导出 KDL。

在新项目中先运行一次 `anvix check`。每次成功分析构建图都会刷新已加载包的目标索引 `.anvix/completions-v1`。补全根据 build、run、test 等命令筛选标签，支持 `:app`、`//pkg:target`、常用交叉编译三元组和 trace ID。按 Tab 只读取本地数据，不运行构建脚本。修改规则后可再次运行 check 刷新。用 `anvix run :app -- --help` 将帮助参数传给目标程序。

## C/C++ 快速开始

```sh
mkdir hello
./anvix init hello
./anvix run hello
./anvix compdb hello --debug
./anvix clean hello
```

在空目录中，`init` 创建 main.cpp、BUILD.ts、rules.ts 和 tsconfig.json。在已有源码的非 Cargo 目录中，只写构建声明和编辑器配置。已有同名文件时拒绝覆盖。`clean` 只清理本项目的 Anvix 动作缓存、CAS 和文件指纹，保留源码、Cargo target 和启动程序。

```ts
const math = cc_library({
  name: "math",
  srcs: glob(["math/**/*.cpp"], ["math/**/*_test.cpp"]),
  publicIncludes: ["math/include"],
});
cc_binary({ name: "app", srcs: ["main.cpp"], deps: [math], standard: "c++20" });
cc_test({ name: "unit", srcs: ["test.cpp"], deps: [math] });
```

- `cc_library` 生成静态库，`cc_shared` 生成动态库，`cc_binary` 和 `cc_test` 生成可执行文件。GCC/G++ 按源文件预处理，Rayon 并行编译，ar 归档，G++ 链接。daemon 在支持的 GCC 和 Clang 调用中用 `-MD` 记录源文件和传递头文件（含系统头）。文件指纹、相关目录和工作区布局不变时，校验对象文件后跳过预处理。新增同名头文件会触发重新解析。使用 Zig、特殊驱动参数、时间宏或无法解析依赖文件时仍执行预处理。动态库使用本地缓存路径，移动二进制时需另行处理运行时依赖。
- `includes` 用于本目标，`publicIncludes` 同时传递给下游。使用 `flags` 设置编译选项，`linkFlags` 设置链接选项。`--debug` 使用 -g -O0，默认的 `--release` 使用 -O2 -DNDEBUG。
- `compdb` 写入工作区根目录的 compile_commands.json，按需构建生成源码的目标。添加、删除源文件后重新执行该命令。
- `glob(include, exclude?)` 返回按路径排序的包内文件，跳过子包、独立工作区、符号链接及构建缓存。每次分析时重新展开，所以增删匹配文件不需要修改 BUILD.ts。

## 交叉编译

### 从 Linux 交叉构建 Anvix CLI

在 Anvix 仓库根目录，给项目固定的 nightly 安装目标标准库。以下流程使用 Zig 0.17.1、cargo-zigbuild 0.24.1 和 GNU tar。

```sh
rustup target add x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu
./anvix build --target x86_64-pc-windows-gnu --zig //release:archive
./anvix build --target aarch64-apple-darwin --zig //release:archive
./anvix build --target x86_64-apple-darwin --zig //release:archive
./anvix build --target aarch64-unknown-linux-gnu --zig //release:archive
```

只需要可执行文件时把目标换成 `:anvix`。构建 `//release:archive` 时，Anvix 为宿主机编译打包工具，由它执行 `bundle --binary` 复制目标文件和许可证。最后一行给出 `anvix-<triple>.tar.gz` 的缓存路径。发布工作流在同一台 Ubuntu runner 上构建 Linux x86_64 原生包和上述四个交叉编译包。

macOS 与 Windows 支持处于实验阶段。两个平台默认前台执行，显式请求 Linux daemon 会报错。Windows 使用 Job Object 管理服务，重新计算文件内容哈希以验证缓存。Linux 保留 inotify、reflink 和常驻进程优化。

Linux 构建 macOS CLI 时，根 `BUILD.ts` 通过目标专属的 Rust 链接参数引入 `crates/anvix-platform/darwin/` 下的文本链接声明，覆盖 tsrs 文件监听使用的 CoreFoundation 和 CoreServices 导入。它们仅描述符号，运行时由 macOS 提供实现。升级 tsrs 后需复核导入表。其他依赖 Apple 框架的项目仍可能需要完整 SDK。

### 交叉构建其他项目

在 Linux 宿主机上，用 `--target` 传入 Rust 目标三元组。对于有 Cargo.toml 的普通 Rust 二进制项目，可以直接在项目目录执行以下命令。

```sh
# 需要当前项目使用的 Rust 工具链中安装目标标准库
rustup target add aarch64-unknown-linux-gnu
# 已配置 Cargo 交叉链接器时
anvix build --target aarch64-unknown-linux-gnu
# 使用已安装的 Zig 和 cargo-zigbuild 提供链接工具
anvix build --target aarch64-unknown-linux-gnu --zig
# 复用 daemon，直接使用单个 Cargo 目标的原生产物
anvix build --debug --cargo-native --target aarch64-unknown-linux-gnu --zig :app
```

`--target=TRIPLE` 也可用。目标平台会出现在 plan、trace 和 C/C++ 的 compile_commands.json 中。watch 保持本次选择。未传入时沿用各规则的默认行为。带 `--target` 的 run 和 test 会拒绝执行，需将产物交给目标设备或模拟器。旧版小写 build.ts 项目需迁移到 BUILD.ts 或使用 Cargo 自动发现。

| 规则 | 行为 |
| --- | --- |
| Cargo | 给 Cargo 传递 `--target`。已有规则的 target 若与命令行冲突会报错。加 `--zig` 时使用 cargo-zigbuild，仍按 Cargo JSON 消息定位产物。 |
| C/C++ | 默认通过 Clang 的 `--target` 预处理和编译，使用 ar 归档、LLD 链接。目标系统的头文件和库需要另行提供，可通过 flags 和 linkFlags 指定 sysroot。加 `--zig` 时改用 zig cc、zig c++ 和 zig ar。动态库命名沿用 Linux 约定。 |
| Go | go_binary 及自动发现的 Go 项目按三元组设置 GOOS、GOARCH 和 CGO_ENABLED=0，仅支持纯 Go 交叉构建。 |
| Zig | zig_binary 传入 `-target`，build.zig 项目传入 `-Dtarget`。例如 aarch64-unknown-linux-gnu 映射为 aarch64-linux-gnu。 |

在 BUILD.ts 中，`__host` 表示运行 Anvix 的机器，`__target` 的类型是 `string | undefined`。下例中的 generator 以宿主配置编译和运行，生成的 C 源码再按目标配置编译。

```ts
const generator = cc_binary({name: "generator", srcs: ["generator.c"]});
const generated = genrule({
  name: "source",
  tool: generator,
  args: ["{out}", __target ?? __host.arch],
  out: "generated.c",
});
cc_library({name: "core", srcs: [], deps: [generated]});
```

```sh
anvix build --target aarch64-unknown-linux-gnu --zig :core
anvix compdb --target aarch64-unknown-linux-gnu --zig :core
```

作为 tool 传入的 Artifact 及其依赖以宿主配置重新分析，在 plan 中带有 `[host]` 后缀。普通 deps 保持目标配置。genrule 的外部命令在宿主机执行，编译第三方 SDK 的脚本仍需自行选择目标工具链和库。可在 args 或 env 中使用 `{target}`，交叉构建时替换为原始三元组。自定义 tool_build 必须显式使用这个占位符。uv wheel 和同步操作暂不支持跨平台。Anvix 不会自动安装交叉编译器、Rust 标准库或 SDK。

## 目标与规则

工作区目录默认为当前目录。根目标可写作 `hello`、`:hello` 或 `//:hello`。目录名有歧义时用显式标签。跨包引用写作 `//lib:greeting`。`//pkg:all` 选择包内全部目标，`//...` 递归扫描工作区，跳过隐藏目录、node_modules、target 和有 `.anvixroot` 标记的嵌套工作区。工程目录放在命令后面，程序实参放在 `--` 后面。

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
- 用 `cargo_workspace` 导入工作区，或用 `cargo_binary`、`cargo_library`、`cargo_test` 单独声明目标。详见[接入 Cargo 项目](#接入-cargo-项目)。
- `genrule` 在包目录运行工具，每个 `args` 元素是独立参数。可使用 `{src:0}`、`{dep:0}`、`{out}`、`{dir}`、`{profile}` 引用输入、依赖产物、输出文件、动作目录及 Cargo 配置名。示例见 [lib/BUILD.ts](examples/graph/lib/BUILD.ts)。
- `command_test` 支持将产物用作工具或参数，在依赖成功后执行，退出码非零时失败。设置 `manual: true` 后仅在显式选择时执行。
- 使用 [规则 SDK](sdk/core.ts) 的 `rule<Options, Info>` 定义自定义规则。每次 `ctx.actions.run` 生成一个有独立缓存的目标。默认使用调用方的目标名，中间动作须指定不同名称。返回的 Provider 可以携带类型化元数据和 Artifact，作为其他规则的依赖。跨包仍用标签引用主产物。见 [发行包规则](rules/distribution.ts)。

## 类型检查

每个包的入口和 `rules/` 下全部 `.ts` 文件一起交给 tsrs，包括未导入的模块和声明文件。共享函数放在包内 `rules/` 下，用相对路径导入，例如 `import { filters } from "./rules/video.ts"`。规则目录只接受 TypeScript。不要在构建声明中使用 `@ts-nocheck`、`@ts-ignore` 或 `@ts-expect-error`。

两套入口使用内置 [编译选项](template.json) 和对应的 [规则 SDK](sdk/core.ts) 或 [Cargo 声明](sdk.d.ts)。项目 tsconfig 和同名声明文件不会覆盖检查策略。开启 strict、索引访问检查、精确可选属性和声明文件检查。显式 any 和类型断言仍遵循 TypeScript 语义。QuickJS 只能导入本次编译产生的模块。所有选中包及其依赖都通过分析后才调度动作。Anvix 在进程内调用 tsrs，虚拟文件系统只包含本包构建脚本、内置配置、SDK 和标准库。编译器直接把 ESM 交给 QuickJS，并按输入、编译选项、SDK 和 CLI 指纹将模块集合持久化到本地缓存。QuickJS 在每次分析时执行 ESM。

### 文件级增量类型检查

每次编译成功后，Anvix 把 tsrs 的 `.tsbuildinfo` 和这次生成的 ESM 一起保存。整个包命中缓存时直接加载模块。修改某个脚本后，tsrs 会根据内容、导入关系和类型签名重新检查受影响的文件，复用其余文件的语义诊断和未变的输出。修改全局声明可能让整个包重查。工作区增删或移动文件时会重新分析并展开 glob。

daemon、watch 和独立 CLI 进程共享工作区缓存。类型错误不会覆盖上次成功的状态。缓存损坏且无法恢复时会完整检查。输入文件列表、SDK、编译选项或 CLI 变化时，只能复用与这些条件一致的缓存。`anvix clean` 会清除增量状态。

`anvix trace show` 显示本次检查和复用的文件数，包含规则 SDK，排除内置标准库。`anvix trace json` 中的 `ts-check` 事件按文件标记 `checked` 或 `reused`。这些事件标注诊断复用情况，耗时看 `frontend`。整个包命中时不会生成文件级事件。

## 给 Linux Agent 准备运行包

运行 `./anvix build :dist` 可生成受缓存管理的运行包。如果要单独导出到一个尚不存在的目录，可使用以下命令。

```sh
./anvix run :anvix -- bundle target/anvix-linux-x86_64
env -i PATH=/missing "$PWD/target/anvix-linux-x86_64/anvix" check examples/graph
```

运行时只需 `anvix`，复制到架构和系统库兼容的 Linux 主机并保留执行权限。分发时请一并保留 `LICENSE`、`tsrs-LICENSE` 和 `tsrs-NOTICE`。纯 C/C++ 项目可离线执行 check、plan 和 query，无需 Rust、Node 或 npm。含 Cargo 规则的项目还需 Cargo 读取元数据。实际构建仍需项目使用的工具链和 SDK。

`BUILD.ts` 和 `build.ts` 使用内嵌编译器，忽略 `TSRS` 与 `TSRS_LIB_PATH`。若项目显式声明 `tool: "tsrs"`，Anvix 会用独立的 `anvix tsrs -- …` 进程运行内嵌的 tsc 驱动，处理真实文件和项目提供的参数。可运行 `anvix tsrs -- --version` 查看版本。

### 发布

[release-plz.toml](release-plz.toml) 使用 Git 标签管理版本，仅发布到 GitHub。维护者在 main 运行 `release-plz update`，审核并提交版本、锁文件与变更日志。发布提交标题以 `chore: release v` 开头，例如 `chore: release v0.1.0`。推送到 main 后，[Release 工作流](.github/workflows/release.yml) 在 Ubuntu 上用 `//release:archive` 生成以下五个包。也可以在 main 手动运行工作流。

| 系统 | 架构 | 发布附件 |
| --- | --- | --- |
| Linux GNU | x86_64 | `anvix-x86_64-unknown-linux-gnu.tar.gz` |
| Linux GNU | ARM64 | `anvix-aarch64-unknown-linux-gnu.tar.gz` |
| macOS | Apple Silicon | `anvix-aarch64-apple-darwin.tar.gz` |
| macOS | Intel | `anvix-x86_64-apple-darwin.tar.gz` |
| Windows GNU | x64 | `anvix-x86_64-pc-windows-gnu.tar.gz` |

工作流验证每个包的二进制格式、架构和许可证，并运行 Linux x86_64 CLI 检查版本和离线类型检查。其余四个包通过 Zig 交叉编译。macOS 和 Windows 支持仍处于实验阶段，工作流没有在这些系统上运行 CLI。

全部构建成功后，release-plz 创建标签和草稿。工作流核对标签指向当前提交，上传五个压缩包和 `SHA256SUMS`，再下载草稿附件并校验。只有全部通过才会公开发布。

## 系统工具链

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

## 构建性能追踪

每次构建默认在工作区 `.anvix/traces/` 保存一份 Chrome Trace Event JSON。无需提前加参数。在运行构建的项目根目录执行以下命令。

```sh
anvix trace                       # 最近一次记录的耗时、慢任务和缓存统计
anvix trace list                  # 按完成时间倒序列出记录和 ID
anvix trace show <id>             # 查看指定记录
anvix trace diff                  # 对比最近两次记录
anvix trace diff <old> <new>      # 对比两个指定 ID
anvix trace json > build.json     # 导出最近一份记录，也可以在 json 后传 ID
```

用 [Perfetto](https://ui.perfetto.dev/) 的 Open trace file 打开 JSON。每个轨道对应一个 Anvix 工作线程。耗时包含子任务，多个线程可以同时工作。diff 按类别和名称汇总时间，不能把各行相加当作总耗时。原始 JSON 的 `traceEvents` 中 `ts` 和 `dur` 单位为微秒。`anvix` 包含命令、目标、模式、成功状态、总时长和文件摘要统计。

- `phase` 分解工作区锁等待、构建图分析、输入检查和执行。`target` 从依赖就绪后开始计时。`cargo` 区分 metadata、输出锁和编译调用，fresh 表示 Cargo 复用了产物。
- `graph reuse` 表示复用了已检查的构建图。`cargo / metadata reuse`、`cargo / dep-info` 和 `cc / depfile` 分别表示省去了 Cargo 元数据查询、Cargo 构建调用和 C/C++ 预处理。`inputs / batch` 区分整批命中、局部更新和首次扫描。外部命令按整体耗时记录，不拆解 rustc 内部阶段。
- `cache` 记录动作命中、恢复、执行或失败。`verify` 表示常驻进程重新检查上次生成的清单。`snapshot`、`hash` 和 `io` 可用于定位快照、BLAKE3 和复制成本。文件大小为逻辑字节数，写时复制不一定产生等量物理写入。
- build、check、plan、query、compdb、test 和每轮 watch 均单独记录，包括返回错误的构建。test 包含测试执行。run 只统计程序启动前的构建。daemon 记录服务端处理时间，不含客户端启动和排队。计时不含追踪文件写入。被强制终止的进程可能没有记录。
- 最近 100 份记录保存在本地，clean 不删除追踪历史。每次最多记录 100000 个事件，超过时用 `anvix.dropped` 标记省略数量。写入失败只打印警告。追踪不保存完整命令行、环境变量或工具输出，分享前仍应检查目标名与文件名。设置 `ANVIX_TRACE=0` 可以关闭。

## 并发控制

```sh
anvix build -j 4 //...
anvix test --jobs 2
ANVIX_JOBS=8 anvix watch :app
```

`-j` 或 `--jobs` 优先于 `ANVIX_JOBS`，默认使用系统可用的并行度。修改并发数会替换工作区 daemon。单线程 Tokio 驱动 DICE，已就绪的动作、C/C++ 编译单元和批量文件检查共享 Rayon 工作线程池。线程池大小由并发数决定。调度线程、DICE 状态线程和外部工具自己的线程另计。

外部构建命令占用工作区 jobserver 的令牌。直接启动的 Cargo 和 GNU Make 可以共享剩余额度。Go 在未指定 `GOMAXPROCS` 时借用空闲额度，命令退出时归还。工具显式指定的并行参数、未接入 jobserver 的工具内部线程和独立工作区可能超出这个预算。通过 `anvix run` 启动的最终程序不受构建调度器控制。

`anvix trace show` 显示本次构建的并发数。JSON 的 `anvix.jobs` 记录预算，`scheduler` 下的 `ready queue` 和 `process slot` 分别记录等待 Rayon 工作线程和外部进程额度的时间。

## 工具版本与缓存

- Anvix 本身使用 [固定的 nightly](rust-toolchain.toml)，DICE 使用 [Cargo.toml](Cargo.toml) 中固定的 Buck2 Git 提交。提交 Cargo.lock 以便 CI 重现 Rust 依赖和 tsrs 版本。
- 外部工具由 PATH 提供。可用团队的工具管理器或固定的 CI 镜像统一编译器、.NET 和 FFmpeg。缓存包含工具文件摘要。启动器背后的版本、系统 SDK、动态库、驱动和环境未完全追踪，切换这些环境时设置新的 `ANVIX_CACHE_SALT` 或在停止构建后清理项目的 `.anvix/cache`。
- DICE 为每个标签维护输入和结果，复用共享依赖，并发计算独立目标。`watch` 使用 notify 订阅 Linux 文件事件，合并短时间内的连续变动，忽略 .git、.anvix、target 和 node_modules 下的事件。手动改动缓存或切换外部工具后请重新启动。
- 文件摘要和动作键使用 BLAKE3。SQLite 在项目的 `.anvix` 下记录设备号、inode、长度和纳秒级 mtime、ctime。只复用时间戳早于本轮构建且元数据一致的记录。daemon 使用 quick_cache 分片缓存约 16,384 条文件指纹。内存未命中时查询 SQLite，再未命中才重算。用 `ANVIX_STATS=1` 或 `anvix trace show` 查看内存和 SQLite 的命中次数，JSON 中的 `anvix.fingerprint_hits` 分别记录 memory 和 sqlite。对至少 512 个源文件的目标，daemon 并行核对元数据，只更新变动文件的摘要，最多保留 16 批。批次命中单独记入 trace。时间戳或文件通知不可靠时可用 `ANVIX_REHASH=1` 关闭这些快速路径，强制重算磁盘文件摘要。
- `.anvix/cache/blake3-v1` 保存动作清单与可执行产物。该目录与旧 SHA-256 缓存分开，升级后首次构建会重新生成产物。`.anvix/cas/blake3` 按内容去重存储文件，优先使用写时复制，不支持时回退到普通复制。缺失的产物从 CAS 校验恢复并保留权限。已改动的产物、异常清单或无法恢复的文件会触发动作重跑。当前不自动回收历史缓存。
- 请声明所有文件输入并保证生成过程确定。仅用于可信工程，工具能运行任意命令。当前没有操作系统沙箱或远程执行。JS 工作区任务可单独启用 HTTP 远程缓存。

### 为 Cargo 提供原生 SDK

构建规则可以通过 `__host.os` 和 `__host.arch` 选择宿主平台的依赖，例如 Linux x86_64 对应 `linux` 和 `x86_64`。操作系统和架构参与 genrule 缓存键。参数和环境变量未使用 `{profile}` 或 `{configuration}` 时，genrule 在 Debug 和 Release 之间共享结果。

Cargo 规则和命令规则都支持 env。使用 `{dep:0}` 引用第一个依赖的文件，`{depdir:0}` 引用该文件所在目录。例如，假设 `:sdk` 声明的主产物为 sdk/ready，安装目录中还有 lib/pkgconfig，可以写成以下形式。

```ts
const deps = [":sdk"] as const;
const env = {
  PKG_CONFIG_PATH: "{depdir:0}/lib/pkgconfig",
  LD_LIBRARY_PATH: "{depdir:0}/lib",
  CARGO_TARGET_DIR: ".anvix/cargo",
};
cargo_binary({name: "app", deps, env, locked: true});
cargo_test({name: "unit", deps, env, locked: true});
command_run({name: "cargo", tool: "cargo", args: [], deps, env});
```

env 只传给相应子进程。若程序离开构建环境后仍需要动态库，应在构建时写入运行时搜索路径，或通过 command_run 指定启动环境。

如果 SDK 脚本会生成日志或临时标记，可以在 genrule 上指定 `publish: ["include", "lib"]`。这些路径相对于主产物所在目录，例如主产物为 `sdk/ready` 时，会发布 `sdk/ready`、`sdk/include` 和 `sdk/lib`。声明的路径必须有文件，记得包含运行或打包所需的许可证等配套文件。未指定 publish 或传入空数组时，保持原有行为。

Anvix 仍按输入变化重跑脚本。发布目录的路径只取决于标签、主产物路径及对外文件的相对路径、内容和权限。修改未发布的日志不会改变下游的 PKG_CONFIG_PATH，修改已发布的头文件或库会生成新目录。第一次开启 publish 会切换路径，可能触发一次下游重建。

Cargo 可执行文件和库、uv wheel 以及文件资源生成快照时优先使用写时复制，不支持时回退到普通复制。在 Btrfs 上，本轮构建期间更新且至少 64 MiB 的文件使用 1 MiB 缓冲区复制，避免克隆时等待脏数据落盘，代价是可能增加写入量和磁盘占用。用源文件摘要生成快照清单，并检查复制前后的文件元数据。后续缓存命中时仍会核对产物，避免复用被改动的文件。

## JS / TS 工作区

在仓库根目录的 `BUILD.ts` 声明一次任务。包管理器继续管理依赖安装和各包已有的 scripts。Anvix 读取 `pnpm-workspace.yaml` 的 packages 或根 `package.json` 的 workspaces，也支持单包项目。使用 `packages: ["apps/*", "packages/*", "!packages/legacy"]` 可显式选择目录。支持通过 `manager` 指定 npm、pnpm、Bun 或 Yarn。

```ts
const ws = js_workspace({globalInputs: ["tsconfig.base.json"]});
const generated = ["dist/**", ".next/**", "!.next/cache/**"] as const;

const build = ws.task("build", {
  topological: true,
  outputs: generated,
  env: ["PUBLIC_API_URL"],
});

const test = ws.task("test", {deps: [build]});
const lint = ws.task("lint", {inputs: ["src/**/*.ts", "eslint.config.mjs"]});
const dev = ws.service("dev", {deps: [build.upstream()]});
```

任务名对应成员包的脚本名。用变量保存任务对象，可以把它传给函数，或放进其他任务的 `deps`。`build` 引用同包任务，`build.upstream()` 引用上游包的构建任务。中间包没有对应脚本时继续查找其上游。`topological: true` 等价于声明后调用 `build.dependsOn(build.upstream())`。也可用 `test.dependsOn(lint)` 追加依赖。

`deps` 还接受原生规则返回的 Artifact 或显式目标标签。TypeScript 会拒绝裸任务名字符串和作为前置依赖的常驻服务。包依赖按 dependencies、devDependencies、optionalDependencies 和 peerDependencies 中的本地包名匹配，不做版本求解。

```sh
anvix plan build
anvix build --filter '@app/*'
anvix build //packages/ui:build
anvix build lint --since origin/main
anvix test --affected
anvix run dev
```

- `--filter` 按包名或目录 glob 筛选入口，所需的上游目标仍会构建。`--affected` 比较 Git HEAD 和工作区，包含未忽略的未跟踪文件，选中变动包和依赖它们的包。`--since REF` 改用指定版本。成员包之外的变更保守地选中全部包。请把生成目录加入 `.gitignore`。
- 默认输入是包内普通文件，排除已声明的输出、子包和构建缓存。可用 `inputs` 缩小范围。包清单、根清单、锁文件、包管理器配置、全局输入、声明的环境变量、上游结果和工具指纹参与缓存键。脚本仍继承进程环境，请声明影响结果的变量。
- 用包内相对路径声明 `outputs`，目录使用 `dist/**`，可用 `!` 排除文件。命中时校验并恢复声明的普通文件和权限，不清空目录。请避免不同任务写入同一输出。无输出的任务只缓存成功状态。需要每次执行的任务设置 `cache: false`。常驻任务使用 `ws.service()`，前台客户端并发启动选中的服务，任一退出或收到中断时停止整组服务。
- 可选的 HTTP 缓存只用于工作区脚本。设置 `ANVIX_JS_CACHE_URL` 后通过 curl 读取可信对象存储的 `ac/<key>` 清单和 `cas/<blake3>` 文件。另设 `ANVIX_JS_CACHE_WRITE=1` 才会 PUT 上传。下载会核对声明路径和文件摘要，读取失败时本地构建。只连接可信服务并确保声明的输出适合共享。此接口不读取 Turbo 配置或缓存格式。

## 接入 uv 项目

PATH 中需要支持 `uv workspace list --paths` 的 uv（已验证 0.11.26）。只有 pyproject.toml、没有 Anvix 脚本和 Cargo.toml 的项目可直接使用以下命令。若同一目录同时有 Cargo.toml 和 pyproject.toml，默认使用 Cargo，可在 BUILD.ts 中同时调用 `cargo_workspace()` 和 `uv_workspace()`，重名时改用单独命名的规则。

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
- test 在成员根目录和 tests/ 下查找 test*.py，生成 `:包名.test`。当项目依赖或 dev 组直接声明 pytest 时还会查找 *_test.py，并使用 pytest，否则使用 unittest。其他测试布局或依赖组可显式声明 uv_test。

`anvix init` 可生成调用 `uv_workspace();` 的 BUILD.ts。也可以用以下规则自定义目标。project 是相对于 BUILD.ts 的目录，package 用于指定成员。locked、groups、extras 传给 uv run 和 uv sync。wheel 构建使用 uv 的独立构建环境。

```ts
uv_sync({name: "env", project: "python", locked: true});
uv_run({name: "serve", project: "python", args: ["python", "main.py"]});
uv_test({name: "unit", project: "python", groups: ["test"], args: ["pytest", "-q"]});
const wheel = uv_wheel({name: "dist", project: "packages/lib"});
```

uv_wheel 返回可供其他目标依赖的 Artifact。uv_run、uv_test 和 uv_sync 可通过 deps 接收 Rust、C++ 等目标的产物，在子进程中按 ANVIX_DEP_0、ANVIX_DEP_1 等环境变量读取。

## 接入 Cargo 项目

没有 BUILD.ts 或 build.ts 时，Anvix 直接读取 Cargo.toml 所属的工作区，无需 init 或 TypeScript 编译器。假设工作区包含二进制 `server` 和库包 `core-utils`，可在工作区根目录执行以下命令。

```sh
anvix query
anvix plan :server
anvix build :core-utils.lib --debug
anvix run :server -- --help
anvix test                  # 默认成员
anvix test :all             # 所有成员
```

二进制使用 `:bin名`，重名时使用 `:包名.bin名`。每个包有 `:包名.test`，包含库时还有 `:包名.lib`。在工作区根目录省略目标时，build 和 test 遵循 default-members，run 结合 default-run 选择唯一程序。可以用 query 查找具体标签。默认使用 release，传入 `--debug` 选择 dev。

### 本地增量开发

```sh
anvix build --debug --cargo-native :serve
anvix run --debug --cargo-native :serve -- --help
anvix build --no-daemon :serve
anvix daemon status
anvix daemon stop
```

两个选项可以独立使用。默认仍生成独立快照，每条命令使用独立进程。

- `--cargo-native` 适用于单个 Cargo 二进制或库的 build，以及单个 Cargo 二进制的 run。直接使用 Cargo JSON 报告的路径，跳过该顶层产物的哈希、快照和 CAS 写入。依赖仍使用独立快照。后续构建可能覆盖原生产物，执行 cargo clean 可能删除它。如需保留多个版本、并发运行同名产物或分发，请使用默认模式。
- Linux 上的 BUILD.ts 和自动发现项目默认在 build 和 run 时复用工作区 daemon。单次绕过可传 `--no-daemon`，原有 `--daemon` 参数继续可用。小写 build.ts 入口仍在前台构建。客户端负责运行最终程序。后台进程在请求间保留 DICE 状态，串行处理构建，空闲 10 分钟后退出。可在工作区根目录查看或停止它。命令行环境或 CLI 可执行文件发生变化时会替换进程。
- daemon 按目标、模式和平台保留最近 4 个构建图。持有工作区锁后同步读取 Linux inotify 队列，并核对脚本、编译后的模块和项目配置。目录结构变化、监听失效或队列溢出会使旧图失效。无法建立监听时回退到逐次分析。复用生成规则时仍校验缓存清单。后台构建没有交互式标准输入。需要输入的构建工具请使用普通模式。

### Cargo 元数据与产物

daemon 复用工作区元数据。对于本机构建，工作区未发生写入且 Cargo 清单、锁文件、工具配置、产物及其 `.d` 列出的输入均未变化时，可以跳过 Cargo 调用。默认模式仍校验并按需恢复快照。工作区包含自定义 build script、工作区外路径依赖，或使用编译器包装器、规则环境变量、额外依赖、交叉编译时，继续交给 Cargo 检查。修改外部 SDK、系统头文件搜索环境或未声明的隐式依赖后，可用 `--no-daemon` 重新分析并调用工具。

分析阶段调用 `cargo metadata --format-version 1 --no-deps`。plan 的 `cargoPackages` 按 Cargo package ID 索引，包含 manifest、targets、features 和成员间声明的路径依赖 localDependencies，保留依赖别名、用途、可选标记和平台条件。它不含完整的第三方解析图。check 校验构建声明和元数据，检查 Rust 源码仍用 `cargo check`。Cargo 负责解析依赖和增量编译，Anvix 从 Cargo JSON 消息按包和目标提取产物并保存快照。

需要严格类型检查的自定义流程时，工作区可在 BUILD.ts 里写 `cargo_workspace({locked: true});`。也可以只声明所需的目标，例如下面的配置假设 server 包定义了 tls feature 和名为 api 的集成测试。

```ts
cargo_library({name: "core", package: "core-utils"});
cargo_binary({name: "serve", package: "server", bin: "server", features: ["tls"]});
cargo_test({name: "api-test", package: "server", test: "api", locked: true});
```

这些规则还支持 manifest、profile、target、allFeatures 和 noDefaultFeatures。显式 profile 优先于命令行的 debug/release 选择。Cargo.toml 已声明的 Rust 依赖无需重复写入 deps。Anvix 通过 ANVIX_DEP_0、ANVIX_DEP_1 等环境变量传递额外依赖产物，构建二进制或库时还会将 .a、.so、.o 作为链接参数传给 cargo rustc。

### 初始化脚本

工作区根目录、多二进制包或纯库运行 init 时生成 BUILD.ts、rules.ts 和 tsconfig.json。单包单二进制项目保留原有 build.ts 入口，适用于需要资源生成的项目。

```sh
cargo new hello
./anvix init hello
./anvix run hello
./anvix run examples/player
./anvix run examples/score
```

`init` 从 cargo metadata 读取唯一 bin 名，创建 build.ts、anvix.d.ts、tsconfig.json，已有同名文件时拒绝覆盖。将 .anvix/ 加到项目的 .gitignore。可按下面的形式修改 build.ts。

```ts
build({
  bin: "hello",
  cpp: [{ src: "native/lib.cpp", flags: ["-O2"] }],
  assets: {
    DATA: { file: "data.json" },
    GENERATED: {
      tool: "python3", inputs: ["generate.py", "data.json"],
      args: ["generate.py", "data.json", "{out}"], output: "generated.txt"
    }
  }
});
```

DICE 调度 C++ 和资源，g++ 的预处理结果用于追踪头文件。生成完成后通过 cargo rustc 传递链接参数和环境变量，Rust 可以用 `include_str!(env!("GENERATED"))` 读取产物。Cargo 自己判断 Rust 是否重编。此模式支持 init、check、plan、build 和 run。

- [player](examples/player/build.ts) 用 FFmpeg 生成三帧灰度数据，C++ 计算亮度，tsrs 编译 overlay.ts 供程序内的 QuickJS 生成字幕。可在 rules/video.ts 中启用 libplacebo，需要支持该滤镜的 FFmpeg 和 Vulkan。
- [score](examples/score/build.ts) 用 .NET 8 客户端、Rust TCP 服务端和 C++ 做本地点积自测。客户端 DLL 保存在缓存目录。

## 验证

```sh
./anvix test
./anvix test :fmt :lint
./anvix test :smoke
./anvix test :smoke_full
```

集成测试在临时目录中验证增量失效、缓存修复、TS 诊断、C/C++ 编译、Cargo 工具产物和包内测试。最后两个目标需要 FFmpeg，完整版还依赖 .NET 8 和 Vulkan/libplacebo。

## 许可证

Anvix 采用 [Apache License 2.0](LICENSE)（`Apache-2.0`）。第三方组件保留各自的许可证和声明。
