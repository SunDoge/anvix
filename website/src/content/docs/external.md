---
title: 外部源码与补丁
---

在根目录的 `WORKSPACE.ts` 中声明源码来源，在任意包的 `BUILD.ts` 中按名称引用。切换 Git 和 HTTP 压缩包时，只要保持名称和解压后的目录结构一致，构建规则就能继续使用。

## 固定 Git 提交

```ts
import { git } from "anvix/git";

workspace({ name: "demo" });
git.repository({
  name: "hello",
  url: "https://github.com/octocat/Hello-World.git",
  commit: "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d",
});
```

Anvix 调用系统 Git 按完整的 40 位 SHA-1 提交 ID 浅拉取。服务端需要支持按提交拉取。使用私有仓库时可指定 `ssh://git@host/team/repo.git`，预先配置 SSH 或 Git 凭据助手。不要在 URL 中写入凭据。

含子模块的项目需要显式设置 `submodules: "recursive"`。只对信任的仓库启用此选项。Git 源码导出时跳过 Git 元数据、拒绝符号链接，不自动下载 Git LFS 对象。

## 使用 HTTP 压缩包

也可以把上面的 Git 声明替换为同一版本的压缩包。校验值针对下载的原始字节，重新打包后可能变化。生产构建建议固定发布资产并保留镜像。

```ts
import { http } from "anvix/http";

workspace({ name: "demo" });
const commit = "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d";
http.archive({
  name: "hello",
  urls: [`https://codeload.github.com/octocat/Hello-World/tar.gz/${commit}`],
  format: "tar.gz",
  sha256: "39a4b97b9d108782fa7466b07160a2c9227a7da07725ad4110c41be6014e4160",
  stripPrefix: `Hello-World-${commit}`,
});
```

- 按顺序尝试 `urls` 中的镜像。下载失败或校验不匹配时尝试下一项。
- 必须提供 `sha256`、`blake3` 或 `integrity` 中的一项。前两项使用十六进制，后一项使用 `sha384-` 加 Base64。
- 支持 ZIP、tar 和 tar.gz。第一个 URL 不能推断格式时指定 `format`。设置 `stripPrefix` 后只保留指定目录下的内容。
- 无补丁的 HTTP 源码无需安装 Git。

## 在 BUILD.ts 引用源码

```ts
import { external } from "anvix/external";

const hello = external("hello");
genrule({
  name: "readme",
  srcs: [hello.path("README")],
  tool: "cp",
  args: ["{src:0}", "{out}"],
  out: "README",
});
```

`anvix build :readme` 自动准备所选目标用到的源码。路径相对源码根目录，命令参数用 `{src:0}` 引用第一个输入。C/C++ 规则也可以在头文件和包含目录中引用源码。

```ts
import { external } from "anvix/external";

const codec = external("codec");
cc_library({
  name: "codec",
  srcs: codec.glob(["src/**/*.c"], ["src/**/*_test.c"]),
  hdrs: codec.glob(["include/**/*.h"]),
  publicIncludes: [codec.path("include"), codec.root],
});
```

`path()` 和 `root` 只生成引用。`glob()` 需要读取打完补丁的文件列表，因此执行到该表达式时就会准备源码，包括 `check`、`query` 和 `plan`。外部目录中的 `BUILD.ts` 不会被执行。

[Cargo 路径依赖](/cargo/) 可以通过 `externalSources` 引用源码。`anvix fetch` 会在 `.anvix/external/by-name/<name>` 准备固定路径的副本，并继续输出原始快照路径。

## 维护补丁

在独立的上游工作副本中检出指定提交，修改文件并用 `git add` 暂存。回到 Anvix 工作区根目录导出补丁。

```sh
mkdir -p patches
git -C ../hello diff --cached --binary HEAD > patches/hello.patch
```

在 `git.repository` 或 `http.archive` 的选项中加入 `patches: ["patches/hello.patch"]`，将补丁和 `WORKSPACE.ts` 一起提交。每个补丁应基于上一个补丁的结果生成。Anvix 在临时目录中按数组顺序调用系统 `git apply --no-index -p1`。应用失败时会报告文件名并丢弃未完成的快照。

```sh
anvix fetch hello                 # 验证一个来源并打印本地路径
anvix fetch                       # 预取全部外部源码
ANVIX_OFFLINE=1 anvix build :readme
```

修改补丁内容或顺序会生成新的快照，可离线复用已下载的上游源码。请勿直接编辑 `.anvix/external`。运行 `anvix clean` 会清理导出的快照并保留上游 Git 缓存和已校验的压缩包。
