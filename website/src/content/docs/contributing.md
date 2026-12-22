---
title: 从源码构建 Anvix
---

在 Linux x86_64 glibc 上准备 rustup、GCC/G++、binutils、GNU Make 和 GNU sed。首次启动需要网络或已有依赖缓存。

## 构建与测试

在仓库根目录运行以下命令。

```sh
./anvix check
./anvix query
./anvix plan :dist
./anvix build :anvix
./anvix run :anvix -- --version
./anvix test
./anvix test :fmt :lint
```

[根构建文件](https://github.com/SunDoge/anvix/blob/main/BUILD.tyl) 管理本仓库。启动脚本在缺少 `target/release/anvix` 时调用 Cargo 编译第一份 CLI，构建 Anvix 本身无需 npm。之后开发时运行 `./anvix build :anvix` 更新 CLI。修改内置 SDK 或编译器接口导致旧 CLI 无法解析新的构建文件 时，可以用 `ANVIX_BOOTSTRAP=1 ./anvix build :anvix` 强制引导。

仓库启动脚本和 CI 默认使用 Tyle。运行 `ANVIX_FRONTEND=ts ./anvix check` 检查 TypeScript 规则。`examples/player` 和 `examples/score` 仍保留小写的 `build.ts`。运行 `ANVIX_FRONTEND=ts ./anvix run examples/player` 或将目录换成 `examples/score`，不指定目标标签即可使用旧入口。

只构建 CLI 时，用 `./anvix build :anvix` 即可。直接运行 `./anvix build` 还会生成运行包、构建文档站并检查基准脚本。请先安装 mise，Anvix 会按 [WORKSPACE.ts](https://github.com/SunDoge/anvix/blob/main/WORKSPACE.ts) 指定的版本准备 Bun。保留 `rust-toolchain.toml` 是为了让 rustup 在首次编译 CLI 时就能选择相同的 Rust 版本。

启动脚本和 CI 会在编译 Anvix 前由一个独立的引导工具准备 Buck2 的 Cargo 目录源。
工具读取 `Cargo.lock` 中的 Git revision 和 crate 列表，通过 Anvix 的共享部分 Git
缓存只拉取所需目录，并在 `.anvix/cargo-sources/` 生成 Cargo 兼容的清单和文件校验和。
Cargo 锁文件中的原始 Git source 和 revision 保持一致。直接运行 Cargo 前可以先执行一次
`./tools/cargo-bootstrap/prepare`。尚未准备目录源的全新 checkout 仍可使用 Cargo 自身的
浅拉取能力。

## 联调 Tyle

常规 Cargo 构建通过 HTTPS 获取 `Cargo.lock` 锁定的 Tyle 提交，无需预装 Anvix 或预先检出源码。要用本地修改的 Tyle 编译 Anvix，显式启用下面的 Cargo 补丁配置。独立锁文件可避免本地路径影响发布构建。

```sh
./anvix repo edit tyle
# 先独立测试 Tyle，再验证 Anvix 内嵌的编译器。
cargo test --locked --manifest-path repos/tyle/Cargo.toml -p tyle-cli --test lsp
mkdir -p .anvix/tyle-dev
cp Cargo.lock .anvix/tyle-dev/Cargo.lock
cargo run --config .cargo/tyle.toml -- tyle check repos/tyle/examples/gui.tyl
git -C repos/tyle var GIT_AUTHOR_IDENT
git -C repos/tyle var GIT_COMMITTER_IDENT
./anvix repo push tyle --dry-run
```

首次联调时复制一次锁文件即可。在 `repos/tyle` 中编辑和提交 Tyle 文件。工作区干净时，用 `--dry-run` 预览 SSH 推送，去掉该参数才会发送提交。上游合并后切回 `main`，执行 `./anvix repo update tyle`，再用 `anvix.lock` 中相同的 SHA 执行 `cargo update -p tyle --precise <commit>`，一起审核两个锁文件。内嵌检查器接受单个模块，构建入口见 [Tyle 规则](/targets/#使用-tyle-构建)。

## 核心设计原则

新增或修改规则、provider 时，用这三条原则评审公开 API。

1. **显式**。用户选择工具、依赖和构建方式。例如用 `builder: zigbuild({ glibc: "2.35" })` 选择构建后端。普通 Cargo 规则不能因为出现 `glibc` 就切换后端。
2. **明确**。每个 provider 定义自己的类型和配置。尽量让 TypeScript 在执行前拒绝非法组合，例如把 GPG 的 `armor` 传给 `codesign`。为非法组合添加类型检查失败的测试，运行时再校验宿主机是否具备所需工具。
3. **可组合**。规则返回类型化的 `Artifact` 或 `Provider`，可用变量、函数和模块组合。例如把 `sign()` 返回的应用保存为 `signed`，让 ZIP 和 DMG 规则复用同一份签名结果，无需猜测产物路径。

参见[交叉编译](/cross/)和[应用打包](/packaging/)。

## Rust 工作区

各 crate 共享工作区版本，随 CLI 一起交付。

| Crate              | 职责                                                   |
| ------------------ | ------------------------------------------------------ |
| `anvix`            | CLI、基于 petgraph 的依赖图、DICE 增量求值和任务调度   |
| `anvix-package` | 压缩包与安装包、动态库分析和重定位 |
| `anvix-cache` | 本地 CAS、SQLite 文件指纹、产物校验与恢复 |
| `anvix-remote` | OpenDAL、HTTP、S3、REAPI 和 Zstandard 传输 |
| `anvix-trace` | 构建追踪、缓存统计、报告和终端进度 |
| `anvix-typescript` | tsrs 类型检查和增量编译                                |
| `anvix-runtime`    | 内置 SDK 和 QuickJS 执行环境                  |
| `anvix-platform`   | 路径检查、文件匹配、复制、目录发布、Linux 文件事件和服务进程管理 |
| `anvix-sources`    | Git 引用解析、共享对象缓存、补丁生成和源码导出         |

CLI 选择构建目标并调度宿主工具。`anvix-package` 通过 CLI 传入的函数执行命令。`anvix-cache` 校验清单，调用 `anvix-remote` 传输对象。缓存和传输层都用 `anvix-trace` 记录耗时。单独测试这些库时不需要构建 CLI 或加载 QuickJS。

用 `cargo test --workspace --locked` 测试全部成员，或用 `cargo test --locked -p anvix-package` 单独测试一个库。

## 仓库构建目标

Cargo 负责 Rust crate、宏、`build.rs` 和增量编译。构建本仓库时，Anvix 先让 Cargo 判断二进制是否需要更新，再决定能否复用缓存中的产物快照。

| 目标                    | 执行内容                                                                                                          |
| ----------------------- | ----------------------------------------------------------------------------------------------------------------- |
| `:anvix`                | 调用 cargo build --locked，读取 Cargo 的 JSON 产物消息，保存当前二进制的独立快照                                  |
| `:dist`                 | 生成单文件 CLI、Anvix 许可证及 tsrs 许可和声明文件，输出路径见 `//:dist` 行                                       |
| `//release:archive`     | 在 Linux 上用内置归档规则打包 `:dist`，可[交叉构建不同平台的 CLI](/cross/)                                           |
| `:tests`                | 执行整个 Cargo 工作区的单元、集成和文档测试                                                                       |
| `:selfhost`             | 让刚生成的 CLI 再次构建自身                                                                                       |
| `:dist_check`           | 用打包的 CLI 在清空环境变量、PATH 不可用时检查示例                                                                |
| `:graph_example`        | 用新 CLI 构建并测试跨包 C++ 示例                                                                                  |
| `:cross`                | 手动验证 Linux ARM64 产物，需 stable Rust 的 aarch64-unknown-linux-gnu 标准库、cargo-zigbuild、Zig、Go 和 readelf |
| `:fmt`、`:lint`         | 手动运行 rustfmt、Clippy，Anvix 会通过 rustup 补齐组件                                                            |
| `:smoke`、`:smoke_full` | 手动使用本次产物回归测试播放器，完整版还覆盖 Vulkan 和 .NET                                                       |

## 推送前格式检查

安装 mise 后，在仓库根目录执行一次以下命令。hk 只在当前仓库安装 `pre-push` 钩子。

```sh
mise install
mise exec -- hk install --mise
```

推送时，hk 对本次推送涉及的 Rust 和 TypeScript 文件分别运行 rustfmt 和 oxfmt。检查使用待推送提交的文件快照，保留工作区中尚未提交的编辑。格式不符会阻止推送。可以在提交前运行以下命令，检查修复结果后自行提交。

```sh
mise exec -- hk fix --from-ref origin/main
```

也可以用 `mise exec -- hk fix BUILD.ts` 只格式化指定文件。需要额外检查时运行 `mise exec -- hk check --from-ref origin/main`，其中包含 Oxlint。Clippy 由 CI 执行，本地可运行 `./anvix test :lint`。格式检查不需要安装 Bun 或 Node.js。

## 运行测试

[CI 工作流](https://github.com/SunDoge/anvix/actions/workflows/ci.yml) 在 PR 和推送到 `main` 时运行。`lint` 直接执行 Cargo 版本检查、rustfmt 和 Clippy，与 `check` 的 Release 构建并行。两个任务分别缓存各自的编译依赖。`check` 使用同一份候选 CLI 检查构建脚本、运行测试、构建文档并执行性能基准。

推送到 `main` 后，CI 按提交 SHA、操作系统和架构缓存通过测试的 CLI。PR 优先使用基线提交对应的 CLI。未命中时，CI 先保留候选 CLI，再清理工作区 crate 的构建产物，复用 Cargo 仍判定有效的第三方依赖来编译基线。两个版本在同一台 runner 上依次运行[性能基准](/trace/)。

要在本地复现检查，请在仓库根目录执行以下命令。

```sh
./anvix check
./anvix test :fmt :lint
./anvix test
./anvix build //website:build //benchmarks:check
```

`./anvix test` 默认执行 `:tests`、`:selfhost`、`:dist_check` 和 `:graph_example`。测试依赖的构建产物可以复用，每次调用都会重新运行测试。标记为 `manual` 的目标需要按名称指定。

```sh
./anvix test :smoke
./anvix test :smoke_full
```

集成测试在临时目录中验证增量失效、缓存修复、TS 诊断、C/C++ 编译、Cargo 工具产物和包内测试。两个播放器测试目标都需要 FFmpeg，完整版还依赖 .NET 8 和 Vulkan/libplacebo。

## 开发文档站

文档使用 Astro Starlight，中文页面放在 `website/src/content/docs/`，英文页面放在其 `en/` 子目录中。两种语言使用相同文件名，请同步更新。自定义首页和导航文案在 `website/src/ui.ts` 中维护。安装 mise 后，在仓库根目录运行以下命令。

```sh
./anvix run //website:dev
```

开发服务器支持热更新。停止服务器后，用以下命令检查并构建静态站点。

```sh
./anvix build //website:check
./anvix build //website:build
```

`website/BUILD.tyl` 用 [bun_project()](/workspace/) 声明站点任务。构建依赖 Astro 和 TypeScript 检查，产物写入 `website/dist/`。在仓库根目录运行 `./anvix run //website:preview` 可预览静态站点和搜索功能。
