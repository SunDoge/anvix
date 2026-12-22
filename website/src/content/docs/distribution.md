---
title: 运行包与发布
---

运行 `./anvix build :dist` 可生成受缓存管理的运行包。如果要单独导出到一个尚不存在的目录，可使用以下命令。

```sh
./anvix run :anvix -- bundle target/anvix-linux-x86_64
env -i PATH=/missing "$PWD/target/anvix-linux-x86_64/anvix" check examples/graph
```

运行时只需 `anvix`，复制到架构和系统库兼容的 Linux 主机并保留执行权限。分发时请一并保留 `LICENSE`、`tsrs-LICENSE` 和 `tsrs-NOTICE`。纯 C/C++ 项目可离线执行 check、plan 和 query，无需 Rust、Node 或 npm。含 Cargo 规则的项目还需 Cargo 读取元数据。实际构建仍需项目使用的工具链和 SDK。

`BUILD.ts` 和 `build.ts` 使用内嵌编译器，忽略 `TSRS` 与 `TSRS_LIB_PATH`。若项目显式声明 `tool: "tsrs"`，Anvix 会用独立的 `anvix tsrs -- …` 进程运行内嵌的 tsc 驱动，处理真实文件和项目提供的参数。可运行 `anvix tsrs -- --version` 查看版本。

## 发布

[Release 工作流](https://github.com/SunDoge/anvix/blob/main/.github/workflows/release.yml) 在每次推送到 `main` 时运行。日常开发无需手动改版本号或使用特定的提交标题。

1. 普通提交进入 `main` 后，release-plz 根据上一个 Git 标签和提交记录计算下一版本。有可发布的变更时，它会创建或更新 Release PR，其中包含 `Cargo.toml`、`Cargo.lock` 和 `CHANGELOG.md` 的变更。
2. 维护者审核版本号和变更日志，确认后合并 Release PR。保留机器人创建的 `release-plz-` 分支名前缀，release-plz 通过关联的 PR 识别发布提交。
3. 合并触发下一次工作流。release-plz 创建 `v<版本号>` 标签和 GitHub Release 草稿，随后五个 Ubuntu 任务并行构建并验证各自的 CLI 包。只有全部成功，发布任务才会汇总附件并生成校验和。

所有 Rust crate 通过 `version.workspace = true` 继承根目录 `Cargo.toml` 中的 `workspace.package.version`。release-plz 更新这个共享版本，CI 检查所有成员的版本是否一致。

[发布配置](https://github.com/SunDoge/anvix/blob/main/release-plz.toml) 只为`crates/anvix` 创建 GitHub Release。内部 crate 使用各自的 `<crate>-v<版本号>` 标签跟踪变更。即使只修改内部 crate，变更也会纳入 CLI 的版本计算和更新日志。工作区不向 crates.io 发布。

首次启用时，在[仓库的 Actions 设置](https://github.com/SunDoge/anvix/settings/actions)中检查 **Workflow permissions** 下的 **Allow GitHub Actions to create and approve pull requests**。工作流使用内置的 `GITHUB_TOKEN` 创建和更新 PR，合并由维护者决定。

### 发布附件

| 系统        | 架构          | 发布附件                                 |
| ----------- | ------------- | ---------------------------------------- |
| Linux GNU   | x86_64        | `anvix-x86_64-unknown-linux-gnu.tar.gz`  |
| Linux GNU   | ARM64         | `anvix-aarch64-unknown-linux-gnu.tar.gz` |
| macOS       | Apple Silicon | `anvix-aarch64-apple-darwin.tar.gz`      |
| macOS       | Intel         | `anvix-x86_64-apple-darwin.tar.gz`       |
| Windows GNU | x64           | `anvix-x86_64-pc-windows-gnu.tar.gz`     |

发布使用 `tools/xtask` 中的独立 Rust 工作区，通过 `cargo zigbuild --locked --release` 构建 CLI。xtask 有自己的锁文件，不依赖任何 Anvix crate。在 Linux 上安装 Zig、cargo-zigbuild、LLVM 和目标平台的 Rust 标准库后，可从仓库根目录复现发布包。若工具名带版本号，用 `LLVM_STRIP` 指定。

```sh
LLVM_STRIP=llvm-strip-18 cargo xtask release x86_64-unknown-linux-gnu target/dist
# 五个平台的包都生成到同一目录后执行
cargo xtask checksums target/dist
```

Linux 的 glibc 基线为 2.35。Linux 和 Windows 使用 `--strip-unneeded`，macOS 使用 `--strip-all`。xtask 解包验证二进制格式、架构和许可证后才导出压缩包。仅在 Linux x86_64 上运行新 CLI 的 `--version`。BUILD 文件检查和自举测试由日常 CI 单独执行。macOS 和 Windows 支持仍处于实验阶段。

工作流从标签指向的提交构建。上传前再次核对标签与构建提交一致且 Release 仍为草稿，上传五个压缩包和 `SHA256SUMS`，再下载草稿附件并校验。只有全部通过才会公开发布。

### 失败后重试

如果已经创建草稿，但构建或上传失败，在原工作流中选择 **Re-run failed jobs**。重新运行整个工作流时，只有标签指向该次推送的提交或合并提交的第二父提交（Release PR 分支末尾）的同版本草稿才会继续打包。手动在 `main` 运行工作流也遵循相同的发布条件。

## 许可证

Anvix 采用 [Apache License 2.0](https://github.com/SunDoge/anvix/blob/main/LICENSE)（`Apache-2.0`）。第三方组件保留各自的许可证和声明。
