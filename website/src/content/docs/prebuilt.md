---
title: 预编译原生依赖
---

`native.prebuilt` 将固定摘要的下载、解包和 SDK 使用分成独立步骤。下面的 [GStreamer 示例](https://github.com/SunDoge/anvix/tree/main/examples/prebuilt) 在 Debian 13 x86-64 上使用 Rust 构建，并自动下载校验 `patchelf`。它使用系统的 glibc、GLib 和 GCC 运行库，无需安装 GStreamer 开发包。示例直接调用 C ABI。使用完整 Rust bindings 时还需要声明对应的 GLib 等开发依赖。

```sh
cd examples/prebuilt
anvix package :portable
ANVIX_OFFLINE=1 anvix package :portable
tar xzf dist/portable-x86_64-unknown-linux-gnu.tar.gz
GST_PLUGIN_SYSTEM_PATH_1_0="" ./bin/media
anvix inspect :staged --libs --json
```

```ts title="BUILD.ts"
import { workspace } from "anvix/cargo";
import { native } from "anvix/native";
import { app, archive } from "anvix/package";
import { host, target } from "anvix/platform";

// This relocation tool runs on the build host.
if (host.triple !== "x86_64-unknown-linux-gnu")
  throw Error("the Debian demo requires an x86_64 GNU/Linux host");
const tools = native.prebuilt({
  name: "elf-tools",
  version: "0.18.0-1.4",
  sources: {
    "x86_64-unknown-linux-gnu": {
      format: "deb",
      urls: ["https://deb.debian.org/debian/pool/main/p/patchelf/patchelf_0.18.0-1.4_amd64.deb"],
      sha256: "1d39a7973504a4a5eb4101293cca142b83055a5a0f94e1d4286ded2563289b92",
    },
  },
});
const patchelf = tools.file({ name: "patch", path: "usr/bin/patchelf" });
const version = "1.26.2-2";
const pool = "https://deb.debian.org/debian/pool/main/g/gstreamer1.0";
const lib = "lib/x86_64-linux-gnu";
const gst = native.prebuilt({
  name: "gst",
  version,
  sources: {
    "x86_64-unknown-linux-gnu": [
      {
        urls: [`${pool}/libgstreamer1.0-0_${version}_amd64.deb`],
        sha256: "08b463307fbde5496a346b1bb300b465cd22bd326f6f4634f482bf441af28a9b",
        format: "deb",
      },
      {
        urls: [`${pool}/libgstreamer1.0-dev_${version}_amd64.deb`],
        sha256: "40fbcf46c24fa453c96134bb868b1ad664c7815c0cb512cc0ba3c949371f1296",
        format: "deb",
      },
    ],
  },
  stripPrefix: "usr",
  relocatePrefix: "/usr",
  includes: ["include/gstreamer-1.0"],
  libraryDirs: [lib],
  pkgConfigDirs: [`${lib}/pkgconfig`],
  files: [`${lib}/libgstreamer-1.0.so`],
  runtime: {
    directory: lib,
    libraries: ["libgst*.so.*"],
    plugins: { [`${lib}/gstreamer-1.0`]: ["libgstcoreelements.so"] },
    licenses: ["share/doc/libgstreamer1.0-0/copyright"],
  },
});

workspace({ locked: true, native: { libraries: [gst.library] } });
const tree = app({
  name: "staged",
  binary: ":media",
  executable: "media",
  runtimeDeps: [gst],
  linux: {
    patchelf,
    libraries: {
      system: [
        "libgcc_s.so.*",
        "libc.so.*",
        "ld-linux*",
        "libgobject-*",
        "libglib-*",
        "libgmodule-*",
        "libm.so.*",
      ],
    },
  },
});
archive({ name: "portable", tree, format: "tar.gz" });
```

## 配置 SDK

- `sources` 按 `anvix/platform` 的完整 `target.triple` 匹配，包含架构、OS 和 ABI。交叉构建时传入 `--target`，不能仅在 Cargo 规则上设置目标。缺少对应来源会在分析时失败。多个目标可引用同一个 Universal 包。
- 单个来源的 `urls` 是镜像，按顺序回退。来源数组则合并所有包，适用于分开的运行时和开发包。重复文件或越界链接会报错。原始文件可通过 `gst.downloads` 获取，`gst.sdk` 指向 SDK 根目录内的标记文件。用 `gst.file({name: "tool", path: "bin/tool"})` 选择单个文件。
- ZIP、tar、tar.gz、tar.xz、tar.zst 和 deb 由 Rust 解包。deb 仅读取数据归档，不执行安装脚本。先合并各层再处理 `stripPrefix`。只修改应用代码时可复用下载和解包结果。
- `files` 按顺序列出相对 SDK 根目录的静态库、共享库或 Windows 导入库。需要单独描述链接方式时，使用 `native.library({sdk: gst.sdk, linkage: "import", files: ["lib/foo.lib"]})`。`deps: [otherSdk]` 传递编译、链接和运行时需求。
- Cargo 通过 `native: {libraries: [gst.library]}` 接收 SDK，支持与已有 sysroot 组合。路径只作用于当前任务及其子进程，包括 `build.rs`。Anvix 根据声明设置 `PKG_CONFIG_PATH`、`LIBRARY_PATH`、`C_INCLUDE_PATH`、`CPLUS_INCLUDE_PATH`，Windows 目标还设置 `LIB`、`INCLUDE`。`relocatePrefix` 将指定目录中 .pc 变量值开头的安装前缀改为相对于 `pcfiledir` 的路径。

## 厂商安装包

`pkg`、`msi`、`exe` 和 `custom` 必须显式提供 `extract: {tool, args}`，例如 `{tool: "msiextract", args: ["-C", "{dir}", "{archive}"]}`。主机工具须能从 PATH 或显式路径找到。`{archive}` 是已校验的原文件，`{dir}` 是由工具创建的临时输出目录。参数直接传递，没有隐式 shell。Anvix 不自动运行安装程序。自定义工具以当前用户权限运行，请只使用可信工具，在 `extract.srcs` 列出辅助脚本。用 `extract.roots` 选择需要合并的相对子目录。

[跨平台示例](https://github.com/SunDoge/anvix/blob/main/examples/prebuilt/rules/runtimes.ts) 用 Windows MSVC 的 MSI 和 macOS Universal 的 pkg 分别打包厂商的 gst-inspect 程序。前者使用 msiextract，后者使用 macOS 的 pkgutil。它们演示运行时分发，编译自己的应用还需匹配的开发包。不同版本的安装器可能需要不同提取工具。Windows 示例假定系统已有 VC 运行库。

## 运行时和发布

将 `runtimeDeps` 交给 `app()`，其输出可复用于多个归档或安装包。`runtime.directory` 是查找动态库的目录。`runtime.libraries` 按导入文件名匹配，`system`、`exclude` 和随包规则不能重叠。默认拒绝未分类的导入。显式声明 `runtime.plugins`，每个模式至少匹配一个文件。插件放在 Linux 的 `lib/<目录名>`、macOS 的 `PlugIns/<目录名>` 或 Windows 的 `<目录名>`，并递归检查其依赖。应用需配置自己的插件搜索路径。`runtime.licenses` 列出许可证文件，按 SDK 名收集。

缓存将文件链接存成普通文件。直接打包 app 树为 tar、ZIP 或 Unix 上的 deb 时会还原同目录库别名。目录链接不支持。macOS 用 `install_name_tool` 重写动态库引用和 ID，再对 `macBundle` 显式调用签名规则，先签内嵌库和插件再签整个应用。发布前应在目标系统上验证加载、签名和许可证要求。
