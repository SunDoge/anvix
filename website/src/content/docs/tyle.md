---
title: Tyle
description: 使用 Tyle 配置工作区、定义构建目标。
---

Anvix 在执行前对 Tyle 脚本进行类型检查。两种前端共用 Rust 构建图，可以逐包迁移。

## 选择入口

Anvix 分别选择根工作区和每个包的入口。两种文件同时存在时默认选 TypeScript，设置 `ANVIX_FRONTEND=tyle` 可以优先选 Tyle。只有一个文件时直接使用它。选中的文件有错误时，分析会停止。

```sh
anvix tyle check WORKSPACE.tyl
anvix tyle check BUILD.tyl
ANVIX_FRONTEND=tyle anvix plan //...
ANVIX_FRONTEND=ts anvix plan //...
```

## 配置工作区

在 `WORKSPACE.tyl` 返回一条项目声明和所需的 Provider。Git 引用与 TypeScript 共用 `anvix.lock`。工作区还可以声明 HTTP 归档、供 TypeScript 包使用的 npm 依赖和远程缓存。

```text
pub fn workspace() -> Vec<WorkspaceRule> {
    [
        .Project(.{ name: "demo", members: ["website"] }),
        .Toolchain { name: "bun", version: "1.4.5", provider: .Mise },
        .Rust { version: "stable", provider: .{ components: ["clippy"] } },
    ]
}
```

在 `website/BUILD.tyl` 里关联本地 `package.json` 的脚本。原始脚本名含冒号时，用 `script` 指定它。

```text
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let check = js_task("check");
    let web = js_task("web", .{
        script: .Some("build:web"), depends_on: [check.name], outputs: ["dist/**"],
    });
    [bun_project([check, web])]
}
```

## 组合规则

把每条规则都放进返回值，用 `artifact` 把产物传给下游。没有产物的步骤用 `after` 表达顺序依赖，前一步成功就可以继续。

```text
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let lib = cc_library("core", ["core.c"]);
    let app = cc_binary("demo", ["main.c"], .{ deps: [lib.artifact] });
    let verify = cc_test("suite", ["tests.c"], .{ deps: [lib.artifact] });
    [lib.rule, app.rule, verify]
}
```

用 `anvix tyle sdk` 查看当前 CLI 的完整声明。入口通过 `import "local/rules";` 引用本地模块，模块内部可以导入 `"anvix"`。Anvix 会跟踪被导入的源码和目录成员变化。

| 用途 | Tyle 入口 |
| --- | --- |
| Cargo | `cargo_binary`、`cargo_library`、`cargo_suite`、`cargo_workspace` |
| C 和 C++ | `cc_binary`、`cc_library`、`cc_shared`、`cc_test` |
| JavaScript 和 Python | `bun_project`、`js_workspace`、`uv_workspace`、`uv_sync`、`uv_wheel`、`uv_test`、`uv_run` |
| 原生依赖 | `http_file` → `native_sdk` → `sdk_file` 或 `NativeInputs` |
| 打包 | `app_tree`、`archive_tree`、`deb_tree`、`desktop_package`、`mac_bundle`、`sign_file`、`sign_bundle`、`bundle_dmg` |
| 部署 | `docker_build`、`docker_save`、`docker_archive`、`systemd_service`、`systemd_deployment` |
| 命令 | `build_step`、`tool_build`、`tool_binary`、`tool_test`、`gen_rule`、`command_run`、`command_test`、`unsafe_bash` |

用 `ctx.target` 按目标三元组选择 SDK 下载源，按链接顺序列出原生库，显式选择构建后端。生成 systemd 部署目标不会启动服务。Bash 命令只在执行阶段运行，可通过 `anvix audit` 检查声明。

## 读取配置

`read_json` 返回经过验证的 JSON 文本，`read_toml` 把 TOML 转成 JSON 文本。用 Tyle 类型解码结果。下面的例子假设 `version.toml` 包含 `version = "1.2.3"`。两个函数都会跟踪包内文件，拒绝越界路径，并限制单个文件不超过 8 MiB。

```text
import "anvix" as host;

struct Version { version: str }

pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let data = host::read_toml("version.toml");
    let info = json::decode(Version, data).unwrap_or(Version { version: "unknown" });
    [write_file("version", "version.txt", info.version).rule]
}
```

SDK 还提供 `glob`、相对路径操作、语义版本比较函数 `compare` 和 `satisfies`，以及用于 UTF-8 文本的 `sha256`、`sha512` 和 `blake3`。分析期间不会执行 Shell 命令。

## 迁移说明

需要直接导入 npm 模块的包可以保留 TypeScript。直接构造旧版 `Rule::CargoBuild` 的代码请改用公开的 `cargo_binary` 函数。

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
pub fn build(ctx: BuildContext) -> Vec<Rule> {
    let ui = tyle_bundle("ui", "ui/main.tyl",
        ["ui/types.tyl", "tyle.toml", "tyle.lock"], ["view", "update"]);
    [ui.rule]
}
```

自定义宿主编译器使用
`tyle_compile("ui", compiler.artifact, "ui/main.tyl", "ui.bin", sources)`，
记得在返回的构建图里包含编译器规则。
