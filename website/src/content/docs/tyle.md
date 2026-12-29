---
title: Tyle
description: 使用 Tyle 配置工作区、定义构建目标。
---

Anvix 在执行前对 Tyle 脚本进行类型检查。两种前端共用 Rust 构建图，可以逐包迁移。

## 导入 SDK 模块

每个文件都要显式导入使用的模块，SDK 不注入全局名称。`name` 是 Anvix 目标名，Cargo 的 `package` 和 `bin` 各自默认为 `name`。三者不同时，可以分别指定。

```text
import "anvix/core";
import "anvix/rust";

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let app = rust::binary(.{ name: "app", locked: true });
    let cli = rust::binary(.{
        name: "admin", package: "admin-tools", bin: "admin-cli", locked: true,
    });
    [app.rule, cli.rule]
}
```

## 选择入口

Anvix 分别为根工作区和每个包选择入口。两种脚本同时存在时，优先使用 `--frontend ts` 或 `--frontend tyle` 指定的语言，其次读取 `ANVIX_FRONTEND`。两者都未设置时，安装版 CLI 默认选 TypeScript，Anvix 仓库自己的 `./anvix` 启动脚本默认选 Tyle。只有一种脚本时直接使用它。选中的脚本有错误时，分析会停止，避免掩盖迁移中的问题。

`--fe` 是 `--frontend` 的简写，可放在子命令前后。每次调用只指定一次。

```sh
anvix tyle check WORKSPACE.tyl
anvix tyle check BUILD.tyl
anvix plan --fe tyle //...
anvix plan --fe ts //...
```

## 配置工作区

在 `WORKSPACE.tyl` 返回一条项目声明和所需的 Provider。Git 引用与 TypeScript 共用 `anvix.lock`。工作区还可以声明 HTTP 归档、供 TypeScript 包使用的 npm 依赖和远程缓存。

```text
import "anvix/core";
pub fn workspace() -> Vec<core::WorkspaceRule> {
    [
        .Project(.{ name: "demo", members: ["website"] }),
        .Toolchain { name: "bun", version: "1.4.5", provider: .Mise },
        .Rust { version: "stable", provider: .{ components: ["clippy"] } },
    ]
}
```

在 `website/BUILD.tyl` 里关联本地 `package.json` 的脚本。原始脚本名含冒号时，用 `script` 指定它。

```text
import "anvix/core";
import "anvix/js";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let check = js::script(name: "check");
    let web = js::script(name: "web", options: .{
        script: .Some("build:web"), depends_on: [check.name], outputs: ["dist/**"],
    });
    [js::bun_project([check, web])]
}
```

## 组合规则

把每条规则都放进返回值，用 `artifact` 把产物传给下游。没有产物的步骤用 `after` 表达顺序依赖，前一步成功就可以继续。

```text
import "anvix/cc";
import "anvix/core";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let lib = cc::library(name: "core", sources: ["core.c"]);
    let app = cc::binary(name: "demo", sources: ["main.c"], options: .{ deps: [lib.artifact] });
    let verify = cc::test(name: "suite", sources: ["tests.c"], options: .{ deps: [lib.artifact] });
    [lib.rule, app.rule, verify]
}
```

用 `anvix tyle sdk` 查看当前 CLI 的完整声明。入口通过 `import "local/rules";` 引用本地模块，模块内部可以导入 `"anvix/core"`。Anvix 会跟踪被导入的源码和目录成员变化。

| 用途 | Tyle 入口 |
| --- | --- |
| Cargo | `rust::binary`、`rust::library`、`rust::suite`、`rust::workspace` |
| C 和 C++ | `cc::binary`、`cc::library`、`cc::shared`、`cc::test` |
| JavaScript 和 Python | `js::bun_project`、`js::workspace`、`uv::workspace`、`uv::sync`、`uv::wheel`、`uv::test`、`uv::run` |
| 原生依赖 | `core::http_file` → `native::sdk` → `native::sdk_file` 或 `NativeInputs` |
| 打包 | `package::app_tree`、`package::archive_tree`、`package::deb_tree`、`package::desktop_package`、`package::mac_bundle`、`package::sign_file`、`package::sign_bundle`、`package::bundle_dmg` |
| 部署 | `docker::build`、`docker::save`、`docker::archive`、`systemd::service`、`systemd::deployment` |
| 命令 | `core::build_step`、`tools::tool_build`、`tools::tool_binary`、`tools::tool_test`、`core::gen_rule`、`core::command_run`、`core::command_test`、`core::unsafe_bash` |

用 `ctx.target` 按目标三元组选择 SDK 下载源，按链接顺序列出原生库，显式选择构建后端。生成 systemd 部署目标不会启动服务。Bash 命令只在执行阶段运行，可通过 `anvix audit` 检查声明。

## 读取配置

`host::read_json` 返回经过验证的 JSON 文本，`host::read_toml` 把 TOML 转成 JSON 文本。用 Tyle 类型解码结果。下面的例子假设 `version.toml` 包含 `version = "1.2.3"`。两个函数都会跟踪包内文件，拒绝越界路径，并限制单个文件不超过 8 MiB。

```text
import "anvix/core";
import "anvix/host";
struct Version { version: str }

pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let data = host::read_toml("version.toml");
    let info = json::decode(Version, data).unwrap_or(Version { version: "unknown" });
    [core::write_file(name: "version", out: "version.txt", content: info.version).rule]
}
```

SDK 还提供 `host::glob`、相对路径操作、语义版本比较函数 `host::compare` 和 `host::satisfies`，以及用于 UTF-8 文本的 `host::sha256`、`host::sha512` 和 `host::blake3`。分析期间不会执行 Shell 命令。

## 迁移说明

需要直接导入 npm 模块的包可以保留 TypeScript。直接构造旧版 `Rule::CargoBuild` 的代码请改用公开的 `rust::binary` 函数。

## 在 BUILD.ts 中打包应用脚本

TypeScript SDK 可以为应用生成 Tyle 源码包。先安装 Tyle CLI 并拉取锁定的依赖。

```ts
import { bundle } from "anvix/tyle";

bundle({
  name: "ui",
  source: "ui/main.tyl",
  srcs: ["ui/types.tyl", "tyle.toml", "tyle.lock"],
  entries: ["view", "update"],
});
```

运行 `anvix build :ui` 生成 `ui.tylb`。每个入口对应一个 `--entry` 参数，
同时启用无用代码裁剪。将导入文件和锁文件列入 `srcs`，让文件变更使缓存失效。
可通过 `tool` 指定其他版本的 Tyle CLI。

如果需要自定义编译器，把宿主工具产物传给 `compiler` 并设置 `out`。
Anvix 依次传入源文件路径和输出路径，编译器负责选择入口和产物格式。

在 `BUILD.tyl` 里可以直接声明相同的目标。

```tyle
import "anvix/core";
import "anvix/tyle";
pub fn build(ctx: core::BuildContext) -> Vec<core::Rule> {
    let ui = tyle::bundle(name: "ui", source: "ui/main.tyl",
        sources: ["ui/types.tyl", "tyle.toml", "tyle.lock"], entries: ["view", "update"]);
    [ui.rule]
}
```

自定义宿主编译器使用
`tyle::compile(name: "ui", compiler: compiler.artifact, source: "ui/main.tyl", out: "ui.bin", sources: sources)`，
记得在返回的构建图里包含编译器规则。
