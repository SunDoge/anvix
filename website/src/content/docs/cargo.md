---
title: Rust 与 Cargo
---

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

通过 `workspace`、`binary`、`library` 或 `test` 向 Cargo 和构建脚本提供[预编译 SDK](/prebuilt/)。

## 运行 xtask 或其他 Rust 工具

从 `anvix/cargo` 导入 `binary`，也可以使用 `anvix/rust` 的 `rust.binary`。下面假设 xtask 是带独立锁文件的 Cargo 项目，提供两个子命令。如果工具是工作区成员，可指定工作区清单和 `package`。有多个二进制时用 `bin` 选择。

```ts title="BUILD.ts"
import { binary } from "anvix/cargo";

const xtask = binary({
  name: "xtask",
  manifest: "xtask/Cargo.toml",
  locked: true,
});

xtask.run({
  name: "bindings",
  args: ["bindings"],
});

const schema = xtask.generate({
  name: "schema",
  srcs: ["schema.toml"],
  args: ["schema", "{src:0}", "--output", "{out}"],
  out: "schema.rs",
});
```

```sh
anvix run :bindings
anvix run :xtask -- bindings
anvix build :schema
```

- `run` 声明显式执行的命令，适合原地更新源码。上面前两条命令任选其一。第一条在声明命令的包目录运行，额外参数放在 `--` 后。即使工具二进制命中缓存，每次调用也会执行程序。
- `generate` 返回可供其他规则使用的 Artifact。工具必须写入 `{out}`。用 `srcs`、`deps` 和 `env` 声明完整输入，包括间接引用的头文件、SDK 依赖和相关环境变量。工具二进制和声明的输入都不变时可以复用生成结果。
- 二进制产物实现共享的 `Executable` 接口，本身也是 Artifact，可传给 `genRule` 或 `commandRun`。编译工具所需的 `env` 和 `deps` 写在工具上，运行所需的写在动作上。交叉编译生成目标时，Anvix 为宿主机构建工具。如果生成内容与目标平台有关，请显式传给生成器。

## 本地增量开发

```sh
anvix build --debug --cargo-native :serve
anvix run --debug --cargo-native :serve -- --help
anvix build --no-daemon :serve
anvix daemon status
anvix daemon stop
```

两个选项可以独立使用。默认仍生成独立快照，每条命令使用独立进程。

- `--cargo-native` 适用于单个 Cargo 二进制或库的 build，以及单个 Cargo 二进制的 run。直接使用 Cargo JSON 报告的路径，跳过该顶层产物的哈希、快照和 CAS 写入。依赖仍使用独立快照。后续构建可能覆盖原生产物，执行 cargo clean 可能删除它。如需保留多个版本、并发运行同名产物或分发，请使用默认模式。
- Linux 上的 BUILD.ts 和自动发现项目默认在 build 和 run 时复用工作区 daemon。单次绕过可传 `--no-daemon`，原有 `--daemon` 参数继续可用。小写 build.ts 入口仍在前台构建。客户端负责运行最终程序。后台进程在请求间保留 DICE 状态，串行处理构建，默认在最后一次请求结束 3 小时后退出。可在工作区根目录查看或停止它。命令行环境或 CLI 可执行文件发生变化时会替换进程。
- daemon 按目标、模式和平台保留最近 4 个构建图。持有工作区锁后同步读取 Linux inotify 队列，并核对脚本、编译后的模块和项目配置。目录结构变化、监听失效或队列溢出会使旧图失效。无法建立监听时回退到逐次分析。复用生成规则时仍校验缓存清单。后台构建没有交互式标准输入。需要输入的构建工具请使用普通模式。

## Cargo 元数据与产物

daemon 复用工作区元数据。对于本机构建，工作区未发生写入且 Cargo 清单、锁文件、工具配置、产物及其 `.d` 列出的输入均未变化时，可以跳过 Cargo 调用。默认模式仍校验并按需恢复快照。默认情况下，工作区包含自定义 build script、工作区外路径依赖，或使用编译器包装器、规则环境变量、额外依赖、交叉编译时，继续交给 Cargo 检查。修改外部 SDK、系统头文件搜索环境或未声明的隐式依赖后，可用 `--no-daemon` 重新分析并调用工具。

对有 `build.rs` 的本机二进制，只有在脚本已完整声明输入时才启用 `freshness: "depInfo"`。例如，假设 `mediaSdk` 是生成的 SDK 标记文件。脚本用 `cargo:rerun-if-changed` 声明读取的文件，用 `cargo:rerun-if-env-changed` 声明环境变量。

```ts
import { binary as cargoBinary } from "anvix/cargo";
cargoBinary({
  name: "player",
  package: "plico-player",
  locked: true,
  freshness: "depInfo",
  deps: [mediaSdk],
  env: { PLAYER_LIB_DIR: "{depdir:0}/lib" },
});
```

Linux daemon 将展开后的环境和依赖路径纳入指纹，检查 Cargo 的 `.d`、列出的输入文件、编译产物和工具配置。SQLite 记录保存目标、路径和指纹，不保存环境变量原值。重启后还会检查工作区文件和目录的元数据。扫描超过 16,384 项或无法验证时，放弃跨进程复用。用 `anvix trace json` 查看 `SQLite dep-info` 的命中和失效原因。

没有声明的系统头文件、工具或网络输入可能使旧结果被误用。此类脚本请保留默认行为，或用 `freshness: "cargo"` 强制每次调用 Cargo。交叉编译、编译器包装器和工作区外路径依赖仍交给 Cargo。

分析阶段调用 `cargo metadata --format-version 1 --no-deps`。plan 的 `cargoPackages` 按 Cargo package ID 索引，包含 manifest、targets、features 和成员间声明的路径依赖 localDependencies，保留依赖别名、用途、可选标记和平台条件。它不含完整的第三方解析图。check 校验构建声明和元数据，检查 Rust 源码仍用 `cargo check`。Cargo 负责解析依赖和增量编译，Anvix 从 Cargo JSON 消息按包和目标提取产物并保存快照。

需要严格类型检查的自定义流程时，工作区可在 BUILD.ts 里写 `cargoWorkspace({locked: true});`。也可以只声明所需的目标，例如下面的配置假设 server 包定义了 tls feature 和名为 api 的集成测试。

```ts
import { binary as cargoBinary, library as cargoLibrary, test as cargoTest } from "anvix/cargo";
cargoLibrary({ name: "core", package: "core-utils" });
cargoBinary({ name: "serve", package: "server", bin: "server", features: ["tls"] });
cargoTest({ name: "api-test", package: "server", test: "api", locked: true });
```

这些规则还支持 manifest、profile、target、allFeatures 和 noDefaultFeatures。显式 profile 优先于命令行的 debug/release 选择。Cargo.toml 已声明的 Rust 依赖无需重复写入 deps。Anvix 通过 ANVIX_DEP_0、ANVIX_DEP_1 等环境变量传递额外依赖产物，构建二进制或库时还会将 .a、.so、.o 作为链接参数传给 cargo rustc。

## 引用带补丁的外部源码

在 `WORKSPACE.ts` 中用 [Git 或 HTTP 规则](/external/) 声明名为 `airhand` 的源码。在根目录的 `BUILD.ts` 中指定来源。

```ts
import { workspace as cargoWorkspace } from "anvix/cargo";
cargoWorkspace({ locked: true, externalSources: ["airhand"] });
```

在根目录的 `Cargo.toml` 中使用固定路径。子目录中的清单需要相应调整相对路径。

```toml
[dependencies]
airhand-link = { path = ".anvix/external/by-name/airhand/crates/airhand-link" }
```

`cargoBinary`、`cargoLibrary` 和 `cargoTest` 也接受 `externalSources`。构建、运行和测试会自动准备选中目标的源码。提交或补丁变化时，Anvix 会用新的副本替换旧目录。构建脚本生成的文件留在副本中，不影响原始快照。请保留源码根目录的 `.anvix-source` 文件供 Anvix 管理，勿直接编辑副本。

使用 rust-analyzer 或直接调用 Cargo 前，可先执行 `anvix fetch airhand`。此命令也会更新固定路径。`anvix clean` 清理副本和快照。Cargo 在分析阶段就必须能读取工作区成员的清单，因此外部依赖应放在工作区成员之外，必要时用 `workspace.exclude` 排除。

## 初始化脚本

工作区根目录、多二进制包或纯库运行 init 时生成 BUILD.ts 和 tsconfig.json。单包单二进制项目保留原有 build.ts 入口，适用于需要资源生成的项目。

```sh
cargo new hello
./anvix init hello
./anvix run hello
./anvix run examples/player
./anvix run examples/score
```

`init` 从 cargo metadata 读取唯一 bin 名，创建 build.ts、anvix.d.ts、tsconfig.json，已有同名文件时拒绝覆盖。将 .anvix/ 加到项目的 .gitignore。可按下面的形式修改 build.ts。

```ts
import { build } from "anvix/legacy";
build({
  bin: "hello",
  cpp: [{ src: "native/lib.cpp", flags: ["-O2"] }],
  assets: {
    DATA: { file: "data.json" },
    GENERATED: {
      tool: "python3",
      inputs: ["generate.py", "data.json"],
      args: ["generate.py", "data.json", "{out}"],
      output: "generated.txt",
    },
  },
});
```

DICE 调度 C++ 和资源，g++ 的预处理结果用于追踪头文件。生成完成后通过 cargo rustc 传递链接参数和环境变量，Rust 可以用 `include_str!(env!("GENERATED"))` 读取产物。Cargo 自己判断 Rust 是否重编。此模式支持 init、check、plan、build 和 run。

- [player](https://github.com/SunDoge/anvix/blob/main/examples/player/build.ts) 用 FFmpeg 生成三帧灰度数据，C++ 计算亮度，tsrs 编译 overlay.ts 供程序内的 QuickJS 生成字幕。可在 rules/video.ts 中启用 libplacebo，需要支持该滤镜的 FFmpeg 和 Vulkan。
- [score](https://github.com/SunDoge/anvix/blob/main/examples/score/build.ts) 用 .NET 8 客户端、Rust TCP 服务端和 C++ 做本地点积自测。客户端 DLL 保存在缓存目录。
