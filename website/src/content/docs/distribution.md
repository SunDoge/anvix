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

[release-plz.toml](https://github.com/SunDoge/anvix/blob/main/release-plz.toml) 使用 Git 标签管理版本，仅发布到 GitHub。维护者在 main 运行 `release-plz update`，审核并提交版本、锁文件与变更日志。发布提交标题以 `chore: release v` 开头，例如 `chore: release v0.1.0`。推送到 main 后，[Release 工作流](https://github.com/SunDoge/anvix/blob/main/.github/workflows/release.yml) 在 Ubuntu 上用 `//release:archive` 生成以下五个包。也可以在 main 手动运行工作流。

| 系统 | 架构 | 发布附件 |
| --- | --- | --- |
| Linux GNU | x86_64 | `anvix-x86_64-unknown-linux-gnu.tar.gz` |
| Linux GNU | ARM64 | `anvix-aarch64-unknown-linux-gnu.tar.gz` |
| macOS | Apple Silicon | `anvix-aarch64-apple-darwin.tar.gz` |
| macOS | Intel | `anvix-x86_64-apple-darwin.tar.gz` |
| Windows GNU | x64 | `anvix-x86_64-pc-windows-gnu.tar.gz` |

工作流验证每个包的二进制格式、架构和许可证，并运行 Linux x86_64 CLI 检查版本和离线类型检查。其余四个包通过 Zig 交叉编译。macOS 和 Windows 支持仍处于实验阶段，工作流没有在这些系统上运行 CLI。

全部构建成功后，release-plz 创建标签和草稿。工作流核对标签指向当前提交，上传五个压缩包和 `SHA256SUMS`，再下载草稿附件并校验。只有全部通过才会公开发布。

## 许可证

Anvix 采用 [Apache License 2.0](https://github.com/SunDoge/anvix/blob/main/LICENSE)（`Apache-2.0`）。第三方组件保留各自的许可证和声明。
