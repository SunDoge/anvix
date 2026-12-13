# Anvix

Anvix 是一个 Linux 本地构建系统。用 TypeScript 声明目标，tsrs 做解析、严格类型检查和 ESM 编译，QuickJS 执行声明，Buck2 DICE 计算依赖并调度独立动作。Rust 项目可以直接使用 Cargo，也可以用 `build.ts` 扩展单二进制项目。

## 用 Anvix 开发 Anvix

在 Linux x86_64 glibc 上准备 rustup、npm、GCC/G++、binutils 和 GNU sed。首次启动需要网络或已有依赖缓存。在仓库根目录运行：

```sh
./anvix check
./anvix query
./anvix plan :dist
./anvix build
./anvix run :anvix -- --version
./anvix test
./anvix test :fmt :lint
```

[根构建文件](BUILD.ts) 管理本仓库。启动脚本只在缺少 tsrs 时运行 npm ci，缺少启动用的 `target/release/anvix` 时才调用 Cargo 编译第一份 CLI。之后开发时运行 `./anvix build :anvix` 更新 CLI。修改内置 SDK 或编译器接口导致旧 CLI 无法解析新的 BUILD.ts 时，可以用 `ANVIX_BOOTSTRAP=1 ./anvix build` 强制引导。也可以将 `TSRS` 设为本机原生 tsrs 路径。

| 目标 | 执行内容 |
| --- | --- |
| `:anvix` | 调用 cargo build --locked，读取 Cargo 的 JSON 产物消息，保存当前二进制的独立快照 |
| `:dist` | 用本次构建的 CLI 生成带 tsrs 和标准库的运行目录，输出路径见 `//:dist` 行 |
| `:tests` | 执行本仓库的 Rust 集成测试 |
| `:selfhost` | 让刚生成的 CLI 再次构建自身 |
| `:dist_check` | 用打包的 CLI 在清空环境变量、PATH 不可用时检查示例 |
| `:graph_example` | 用新 CLI 构建并测试跨包 C++ 示例 |
| `:fmt`、`:lint` | 手动运行 rustfmt、Clippy，需安装对应 rustup 组件 |
| `:smoke`、`:smoke_full` | 手动使用本次产物回归测试播放器，完整版还覆盖 Vulkan 和 .NET |

`build` 默认生成 CLI 和发行包。`test` 默认运行非手动的四个测试目标。Cargo 负责 Rust crate、宏、build.rs 和增量编译。即使 Anvix 缓存命中，也会先请 Cargo 判断二进制是否需要更新。测试结果不缓存。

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

- `cc_library` 生成静态库，`cc_shared` 生成动态库，`cc_binary` 和 `cc_test` 生成可执行文件。GCC/G++ 按源文件预处理，Rayon 并行编译，ar 归档，G++ 链接。头文件的改动通过预处理内容追踪，缓存命中仍有预处理成本。动态库使用本地缓存路径，移动二进制时需另行处理运行时依赖。
- `includes` 用于本目标，`publicIncludes` 同时传递给下游。使用 `flags` 设置编译选项，`linkFlags` 设置链接选项。`--debug` 使用 -g -O0，默认的 `--release` 使用 -O2 -DNDEBUG。
- `compdb` 写入工作区根目录的 compile_commands.json，按需构建生成源码的目标。添加、删除源文件后重新执行该命令。
- `glob(include, exclude?)` 返回按路径排序的包内文件，跳过子包、独立工作区、符号链接及构建缓存。每次分析时重新展开，所以增删匹配文件不需要修改 BUILD.ts。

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
- `cargo_binary` 默认以目标名作为 bin 名，可指定 `manifest`、`bin` 和 `locked`。依赖产物通过 ANVIX_DEP_0、ANVIX_DEP_1 等环境变量传给 Cargo。
- `genrule` 在包目录运行工具，每个 `args` 元素是独立参数。可使用 `{src:0}`、`{dep:0}`、`{out}`、`{dir}`、`{profile}` 引用输入、依赖产物、输出文件、动作目录及 Cargo 配置名。示例见 [lib/BUILD.ts](examples/graph/lib/BUILD.ts)。
- `command_test` 支持将产物用作工具或参数，在依赖成功后执行，退出码非零时失败。设置 `manual: true` 后仅在显式选择时执行。
- 使用 [规则 SDK](rules.ts) 的 `rule<Options, Info>` 定义自定义规则。每次 `ctx.actions.run` 生成一个有独立缓存的目标。默认使用调用方的目标名，中间动作须指定不同名称。返回的 Provider 可以携带类型化元数据和 Artifact，作为其他规则的依赖。跨包仍用标签引用主产物。见 [发行包规则](rules/distribution.ts)。

## 类型检查

每个包的入口和 `rules/` 下全部 `.ts` 文件一起交给 tsrs，包括未导入的模块和声明文件。共享函数放在包内 `rules/` 下，用相对路径导入，例如 `import { filters } from "./rules/video.ts"`。规则目录只接受 TypeScript。不要在构建声明中使用 `@ts-nocheck`、`@ts-ignore` 或 `@ts-expect-error`。

两套入口使用内置 [编译选项](template.json) 和对应的 [规则 SDK](rules.ts) 或 [Cargo 声明](sdk.d.ts)。项目 tsconfig 和同名声明文件不会覆盖检查策略。开启 strict、索引访问检查、精确可选属性和声明文件检查。显式 any 和类型断言仍遵循 TypeScript 语义。QuickJS 只能导入本次编译产生的模块。所有选中包及其依赖都通过分析后才调度动作。编译后的 ESM 按源文件、编译选项、SDK、tsrs 和标准库内容缓存。QuickJS 在每次分析时执行 ESM。

## 给 Linux Agent 准备运行包

运行 `./anvix build :dist` 可生成受缓存管理的运行包。如果要单独导出到一个尚不存在的目录，可使用以下命令。

```sh
./anvix run :anvix -- bundle target/anvix-linux-x86_64
env -i PATH=/missing "$PWD/target/anvix-linux-x86_64/anvix" check examples/graph
```

把整个目录复制到架构和系统库兼容的 Linux 主机，保留执行权限。运行包包含 CLI、QuickJS、DICE、原生 tsrs 和标准库声明。直接运行其中的 `anvix` 即可离线执行 check、plan 和 query，无需 Rust、Node 或 npm。设置 `TSRS` 会覆盖随包提供的编译器。该目录不含项目编译器、SDK 和第三方依赖，实际构建仍需准备对应工具。当前构建在 x86_64 Linux 上依赖 glibc 和 libgcc_s。

## 工具版本与缓存

- Anvix 本身使用 [固定的 nightly](rust-toolchain.toml)，DICE 使用 [Cargo.toml](Cargo.toml) 中固定的 Buck2 Git 提交。提交 Cargo.lock 和 package-lock.json 以便 CI 重现 Rust 依赖和 tsrs 版本。
- 外部工具由 PATH 提供。可用团队的工具管理器或固定的 CI 镜像统一编译器、.NET 和 FFmpeg。缓存包含工具文件摘要。启动器背后的版本、系统 SDK、动态库、驱动和环境未完全追踪，切换这些环境时设置新的 `ANVIX_CACHE_SALT` 或在停止构建后清理项目的 `.anvix/cache`。
- DICE 为每个标签维护输入和结果，复用共享依赖，并发计算独立目标。`watch` 使用 notify 订阅 Linux 文件事件，合并短时间内的连续变动，忽略 .git、.anvix、target 和 node_modules 下的事件。手动改动缓存或切换外部工具后请重新启动。
- 文件摘要和动作键使用 BLAKE3。SQLite 在项目的 `.anvix` 下记录设备号、inode、长度和纳秒级 mtime、ctime。只复用时间戳早于本轮构建且元数据一致的记录。`ANVIX_STATS=1` 输出文件摘要复用和重算次数。时间戳不可靠的文件系统可用 `ANVIX_REHASH=1` 强制重算磁盘文件摘要。
- `.anvix/cache/blake3-v1` 保存动作清单与可执行产物。该目录与旧 SHA-256 缓存分开，升级后首次构建会重新生成产物。`.anvix/cas/blake3` 按内容去重存储文件，优先使用写时复制，不支持时回退到普通复制。缺失的产物从 CAS 校验恢复并保留权限。已改动的产物、异常清单或无法恢复的文件会触发动作重跑。当前不自动回收历史缓存。
- 请声明所有文件输入并保证生成过程确定。仅用于可信工程，工具能运行任意命令。当前没有操作系统沙箱、远程执行或远程缓存。

## 接入 Cargo 项目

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
