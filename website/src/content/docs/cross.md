---
title: 交叉编译
---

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

## Linux glibc 版本

### C、C++ 和 Rust 共用一个目标

将同一个工具链传给参与构建的规则。示例假设 Cargo 二进制通过 C ABI 调用原生库。

```ts title="BUILD.ts"
import { zig } from "anvix/zig";
import * as cc from "anvix/cc";
import { rust } from "anvix/rust";

const linux = zig.toolchain({
  target: "x86_64-unknown-linux-gnu",
  glibc: "2.28",
});

const native = cc.library({
  name: "native",
  toolchain: linux,
  srcs: ["number.c", "answer.cpp"],
});

const player = rust.binary({
  name: "player",
  toolchain: linux,
  deps: [native],
});
```

运行 `anvix build :player`。这个 provider 显式选择 Zig CC/C++ 和 cargo-zigbuild。Rust 直接链接原生库时使用 `cargo-zigbuild rustc`。示例已用 Zig 0.17.1 和 cargo-zigbuild 0.24.1 验证。请安装这两个工具和目标平台的 Rust 标准库。支持 `x86_64`、`aarch64`、`i686`、`riscv64gc` 搭配 `-unknown-linux-gnu`。

配置只作用于显式接收它的规则。宿主工具和其他依赖保留各自的配置。C/C++ 规则不要同时指定 `clang`，Rust 规则不要重复设置 `target` 或 `builder`。Rust 调用 C++ 时需导出 C ABI，并确保 C++ 运行库兼容。使用动态库时，在[应用打包](/packaging/)中声明随包分发的库。

### 配置外部构建

沿用上面的 `linux`，按项目选择需要的调用。生成的配置文件是普通 Artifact。Autotools 环境包含 `CC`、`CXX`、`AR` 和 `RANLIB`。

```ts
import { commandRun } from "anvix/core";

const cmake = linux.cmake({ name: "cmake-toolchain" });
const meson = linux.meson({ name: "meson-cross" });

commandRun({
  name: "configure-cmake",
  tool: "cmake",
  args: ["-S", ".", "-B", "build-cmake", "--toolchain", cmake],
});
commandRun({
  name: "configure-meson",
  tool: "meson",
  args: ["setup", "build-meson", "--cross-file", meson],
});
commandRun({
  name: "configure-autotools",
  tool: "./configure",
  env: linux.autotools,
  args: ["--host", linux.target],
});
```

运行选定的命令，例如 `anvix run :configure-cmake`。切换目标时请使用新的构建目录。这些配置通过 PATH 调用 Zig，可向使用它们的命令传入[原生库和 sysroot](/cpp/) 配置编译器和 pkg-config 搜索路径。

### 仅配置 Rust

单个 Rust 二进制或库也可以直接选择 cargo-zigbuild。在规则中指定 Linux GNU 目标，或用 `--target` 传入。

```ts
import { zigbuild } from "anvix/cargo";
import { rust } from "anvix/rust";

rust.binary({
  name: "demo",
  target: "x86_64-unknown-linux-gnu",
  builder: zigbuild({ glibc: "2.35" }),
});
```

临时构建可用 `anvix build --target x86_64-unknown-linux-gnu --zig --glibc 2.35`，等价于 `--target x86_64-unknown-linux-gnu.2.35 --zig`。CLI 版本也用于 Zig 和 Zig C/C++，与规则声明冲突时会报错。多平台项目可用 `target.os === "linux" && target.abi === "gnu"` 限定规则配置。预编译动态库需要单独检查兼容性。

## 各后端行为

| 规则  | 行为                                                                                                                                                                                                                  |
| ----- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Cargo | 给 Cargo 传递 `--target`。已有规则的 target 若与命令行冲突会报错。加 `--zig` 时使用 cargo-zigbuild，仍按 Cargo JSON 消息定位产物。                                                                                    |
| C/C++ | 默认通过 Clang 的 `--target` 预处理和编译，使用 ar 归档、LLD 链接。目标系统的头文件和库需要另行提供，可通过 `native.sysroot` 指定 sysroot。加 `--zig` 时改用 zig cc、zig c++ 和 zig ar。动态库命名沿用 Linux 约定。 |
| Lisette | 按 Go 的映射规则将三元组转换为 `lis build --target GOOS/GOARCH`，关闭 CGO。规则与命令行目标不一致时会报错。 |
| Go    | goBinary 及自动发现的 Go 项目按三元组设置 GOOS、GOARCH 和 CGO_ENABLED=0，仅支持纯 Go 交叉构建。                                                                                                                       |
| Zig   | zigBinary 传入 `-target`，build.zig 项目传入 `-Dtarget`。例如 aarch64-unknown-linux-gnu 映射为 aarch64-linux-gnu。                                                                                                    |

## 宿主平台和目标平台

在 `BUILD.ts` 或规则模块中从 `anvix/platform` 显式导入只读配置。升级后运行 `anvix tsconfig` 刷新编辑器补全。

- `host` 表示运行 Anvix 的平台。`target` 跟随当前构建图的 `--target` 选择，默认等于 `host`。两者都提供 `os`、`arch`、`abi` 和完整的 `triple`。例如 `x86_64-pc-windows-gnu` 的系统为 `windows`，ABI 为 `gnu`。
- `config.profile` 为 `debug` 或 `release`，`config.package` 为包路径。显式传入 `--target` 时 `config.cross` 为真，即使目标与宿主相同。`config.zig` 对应 CLI 的 `--zig`。单条规则指定的 builder 或目标不会改变这些值。

下例中的 generator 以宿主配置编译和运行，生成的 C 源码再按目标配置编译。

```ts
import { genRule } from "anvix/core";
import { binary as ccBinary, library as ccLibrary } from "anvix/cc";
import { config, host, target } from "anvix/platform";

const generator = ccBinary({ name: "generator", srcs: ["generator.c"] });
const generated = genRule({
  name: "source",
  tool: generator,
  args: ["{out}", config.cross ? target.triple : host.arch],
  out: "generated.c",
});
ccLibrary({ name: "core", srcs: [], deps: [generated] });
```

```sh
anvix build --target aarch64-unknown-linux-gnu --zig :core
anvix compdb --target aarch64-unknown-linux-gnu --zig :core
```

作为 tool 传入的 Artifact 及其依赖以宿主配置重新分析，在 plan 中带有 `[host]` 后缀。普通 deps 保持目标配置。genRule 的外部命令在宿主机执行，编译第三方 SDK 的脚本仍需自行选择目标工具链和库。可在 args 或 env 中使用 `{target}`，交叉构建时替换为原始三元组。自定义 toolBuild 必须显式使用这个占位符。uv wheel 和同步操作暂不支持跨平台。可在 [rustup()](/toolchains/) 的 `targets` 中显式声明需要的 Rust 标准库。单独指定构建目标不会自动补齐交叉编译器和 SDK。

## 从 Linux 交叉构建 Anvix CLI

在 Anvix 仓库根目录，给项目固定的 nightly 安装目标标准库。以下流程使用 Zig 0.17.1 和 cargo-zigbuild 0.24.1。

```sh
rustup target add x86_64-pc-windows-gnu aarch64-apple-darwin x86_64-apple-darwin aarch64-unknown-linux-gnu
./anvix build --target x86_64-pc-windows-gnu --zig //release:archive
./anvix build --target aarch64-apple-darwin --zig //release:archive
./anvix build --target x86_64-apple-darwin --zig //release:archive
./anvix build --target aarch64-unknown-linux-gnu --zig //release:archive
```

只需要可执行文件时把目标换成 `:anvix`。构建 `//release:archive` 时，Anvix 为宿主机编译打包工具，由它执行 `bundle --binary` 复制目标文件和许可证。最后一行给出 `anvix-<triple>.tar.gz` 的缓存路径。本地 Linux 构建使用根目录 BUILD 文件声明的 glibc 基线。[发布工作流](/distribution/) 单独设置基线，直接用 Cargo 构建。

macOS 与 Windows 支持处于实验阶段。两个平台默认前台执行，显式请求 Linux daemon 会报错。Windows 使用 Job Object 管理服务，重新计算文件内容哈希以验证缓存。Linux 保留 inotify、reflink 和常驻进程优化。

Linux 构建 macOS CLI 时，根 `BUILD.ts` 通过目标专属的 Rust 链接参数引入 `crates/anvix-platform/darwin/` 下的文本链接声明，覆盖 tsrs 文件监听和 TLS 证书验证使用的 CoreFoundation、CoreServices 和 Security 导入。它们仅描述符号，运行时由 macOS 提供实现。升级 tsrs 或 TLS 依赖后需复核导入表。其他依赖 Apple 框架的项目仍可能需要完整 SDK。
