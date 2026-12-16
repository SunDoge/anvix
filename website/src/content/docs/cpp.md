---
title: C 与 C++
---

```sh
mkdir hello
anvix init hello
anvix run hello
anvix compdb hello --debug
anvix clean hello
```

在空目录中，`init` 创建 main.cpp、BUILD.ts 和 tsconfig.json。在已有源码的非 Cargo 目录中，只写构建声明和编辑器配置。已有同名文件时拒绝覆盖。`clean` 只清理本项目的 Anvix 动作缓存、CAS 和文件指纹，保留源码、Cargo target 和启动程序。

```ts
import { glob } from "anvix/core";
import { binary as ccBinary, library as ccLibrary, test as ccTest } from "anvix/cc";
const math = ccLibrary({
  name: "math",
  srcs: glob(["math/**/*.cpp"], ["math/**/*_test.cpp"]),
  publicIncludes: ["math/include"],
});
ccBinary({ name: "app", srcs: ["main.cpp"], deps: [math], standard: "c++20" });
ccTest({ name: "unit", srcs: ["test.cpp"], deps: [math] });
```

- `ccLibrary` 生成静态库，`ccShared` 生成动态库，`ccBinary` 和 `ccTest` 生成可执行文件。GCC/G++ 按源文件预处理，Rayon 并行编译，ar 归档，G++ 链接。daemon 在支持的 GCC 和 Clang 调用中用 `-MD` 记录源文件和传递头文件（含系统头）。文件指纹、相关目录和工作区布局不变时，校验对象文件后跳过预处理。新增同名头文件会触发重新解析。使用 Zig、特殊驱动参数、时间宏或无法解析依赖文件时仍执行预处理。动态库使用本地缓存路径，移动二进制时需另行处理运行时依赖。
- `includes` 用于本目标，`publicIncludes` 同时传递给下游。使用 `flags` 设置编译选项，`linkFlags` 设置链接选项。`--debug` 使用 -g -O0，默认的 `--release` 使用 -O2 -DNDEBUG。
- `compdb` 写入工作区根目录的 compile_commands.json，按需构建生成源码的目标。添加、删除源文件后重新执行该命令。
- `glob(include, exclude?)` 返回按路径排序的包内文件，跳过子包、独立工作区、符号链接及构建缓存。每次分析时重新展开，所以增删匹配文件不需要修改 BUILD.ts。

## 原生库和 sysroot

用 `anvix/native` 在 C、C++、Cargo 和自定义命令间共享输入。示例假定已声明的可信归档 `sdk.tar` 包含标记文件 `ready`、`root/` 下完整的目标系统文件，以及 `include/` 和 `lib/` 下的 OpenSSL 头文件和静态库。Cargo 包中有名为 `client` 的二进制目标。各 provider 可以分别使用不同的 SDK 产物，路径都从各自标记文件的父目录算起。

```ts title="BUILD.ts"
import * as cc from "anvix/cc";
import { genRule } from "anvix/core";
import { native } from "anvix/native";
import { rust } from "anvix/rust";

const sdk = genRule({
  name: "sdk",
  tool: "tar",
  srcs: ["sdk.tar"],
  args: ["xf", "sdk.tar", "-C", "{dir}"],
  out: "ready",
});
const sysroot = native.sysroot({
  sdk,
  directory: "root",
  includeDirs: ["usr/include"],
  libraryDirs: ["usr/lib"],
});
const crypto = native.library({
  sdk,
  linkage: "static",
  files: ["lib/libcrypto.a"],
  linkFlags: ["-ldl", "-pthread"],
});
const ssl = native.library({
  sdk,
  linkage: "static",
  files: ["lib/libssl.a"],
  includes: ["include"],
  deps: [crypto],
});
const inputs = { sysroot, libraries: [ssl] };
cc.binary({ name: "probe", srcs: ["probe.c"], native: inputs });
rust.binary({ name: "client", native: inputs });
```

- 需要目标文件系统的规则分别传入 `native.sysroot`。编译和链接都会收到 `--sysroot`。目标平台和编译器单独选择。Zig 保留内置 libc，可用 `includeDirs` 和 `libraryDirs` 补充目标目录。仅使用第三方 SDK 时可以省略 sysroot。
- `static` 指定确切的 `.a` 文件。动态库可用 `linkage: "shared", files: ["lib/libfoo.so.1"]`，纯头文件可用 `linkage: "headers", includes: ["include"]`。文件缺失直接报错，找不到静态库不会回退到动态库。动态库应设置 SONAME，并单独声明[运行时打包](/packaging/)。
- 链接时每个库排在自身 `deps` 之前，库文件之后再传入 provider 的 `linkFlags`。`cc.library` 会把原生依赖传给消费者。Cargo 通过 `cargo rustc` 或显式选择的 Zig 构建器把文件和 sysroot 参数传给最终目标。构建脚本可以读取 `TARGET_CFLAGS` 和 `TARGET_CXXFLAGS`。
- SDK 依赖参与可见性检查、构建顺序、缓存失效和 `compdb`。若生产规则指定了 `publish`，须包含消费者使用的目录。

### 外部工具

在 `genRule` 和命令规则中，下列占位符会展开为独立参数，保留路径中的空格。CMake 可用 `-DCMAKE_SYSROOT={sysroot}`。

```ts
genRule({
  name: "external",
  tool: "cc",
  native: inputs,
  srcs: ["probe.c"],
  args: ["{native:cflags}", "probe.c", "{native:ldflags}", "{native:libs}", "-o", "{out}"],
  out: "external",
});
```

读取环境变量的工具可使用 `CFLAGS`、`CXXFLAGS`、`LDFLAGS` 和 `LIBS`。若工具不读取这些变量，请用参数占位符。sysroot 设置 `PKG_CONFIG_SYSROOT_DIR` 并替换宿主机的 pkg-config 搜索路径。它的 `pkgConfigDirs` 默认为 `usr/lib/pkgconfig` 和 `usr/share/pkgconfig`，多架构目录需显式添加。库的 `pkgConfigDirs` 填入 `PKG_CONFIG_PATH`。sysroot 无法隔离任意构建脚本对宿主机的访问。
