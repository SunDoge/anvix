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
