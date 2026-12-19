---
title: 外部源码与补丁
---

在根目录的 `WORKSPACE.ts` 中声明源码来源，在任意包的 `BUILD.ts` 中按名称引用。切换 Git 和 HTTP 压缩包时，只要保持名称和解压后的目录结构一致，构建规则就能继续使用。

## 固定 Git 提交

```ts
import { workspace } from "anvix/workspace";
import { git } from "anvix/git";

workspace({ name: "demo" });
git.repository({
  name: "hello",
  url: "https://github.com/octocat/Hello-World.git",
  commit: "7fd1a60b01f91b314f59955a4e4d4e80d8edf11d",
});
```

Anvix 调用系统 Git 按完整的 40 位 SHA-1 提交 ID 浅拉取。服务端需要支持按提交拉取。使用私有仓库时可指定 `ssh://git@host/team/repo.git`，预先配置 SSH 或 Git 凭据助手。不要在 URL 中写入凭据。

## 从 Git submodule 迁移

假设主项目把编解码库放在 `third_party/codec`。先查看主仓库实际记录的提交和远端地址。

```sh
git ls-tree HEAD -- third_party/codec
git config -f .gitmodules --get-regexp '^submodule\..*\.url$'
```

1. 从第一条命令的 `160000 commit` 行复制完整提交 ID。用它填写 `git.repository` 的 `commit`，名称设为 `codec`。将相对地址或 `git@host:team/repo.git` 转为绝对 URL，例如 `ssh://git@host/team/repo.git`。
2. 运行 `anvix fetch codec`。把构建脚本中指向 `third_party/codec` 的路径替换为[外部源码引用](#在-buildts-引用源码)。如果上游已有可信的构建规则，也可以[直接引用目标](#引用上游构建目标)。
3. 在未初始化子模块的新工作副本中验证构建和测试。检查 CI、打包脚本和编辑器配置中是否还有旧路径，再移除子模块。先保存子模块内尚未提交的修改。

后续需要修改上游源码时，可用[本地覆盖](#本地联调)切换到独立工作副本。准备好交付的更改可以[导出为补丁](#维护补丁)。

## 跟踪分支或标签

在 `commit`、`branch`、`tag` 中选择一个。可以在 `WORKSPACE.ts` 中跟踪内部仓库的分支，同时让团队使用同一个提交。

```ts
import { workspace } from "anvix/workspace";
import { git } from "anvix/git";

workspace({ name: "player" });
git.repository({
  name: "codec",
  url: "ssh://git@example.com/team/codec.git",
  branch: "main",
  buildFile: true,
});
```

首次需要源码时，Anvix 解析分支或标签（包括附注标签），导出并验证补丁，把 URL、完整 Git 引用和提交 ID 写入 `anvix.lock` 的 `sources`。把锁文件和声明一起提交。后续构建使用锁定的提交。直接指定 `commit` 的仓库无需另写版本锁。

```sh
anvix fetch codec
anvix update codec
anvix update
ANVIX_LOCKED=1 anvix build
```

`update codec` 只更新指定来源。`update` 刷新所有分支和标签并清理不再使用的源码锁。所有选中来源都拉取成功且补丁验证通过后，才一次性写入锁文件。更新前先移除对应的本地覆盖。`ANVIX_LOCKED=1` 禁止更改锁文件和使用本地覆盖，适合 CI。离线构建另设 `ANVIX_OFFLINE=1`。

### 检出选项与缓存

- 常规 Git 拉取按 URL 共享裸仓库中的对象，工作区各自导出源码。默认缓存位置为 `$XDG_CACHE_HOME/anvix/git` 或 `~/.cache/anvix/git`，可设置 `ANVIX_GIT_CACHE`。私有仓库请使用仅可信用户可访问的目录。
- `sparse: ["src", "include"]` 使用 Git 的 cone 模式，包含指定目录和祖先目录的直属文件。Anvix 按需下载文件内容，通过 URL 在不同工作区和稀疏目录选择之间共享部分 Git 对象。新工作区可以离线导出已经缓存的路径，缺失对象需要联网拉取。实际传输量取决于服务端的过滤支持，不能同时开启递归子模块。
- 含子模块的仓库需要显式设置 `submodules: "recursive"`。只对可信来源启用。主仓库中的 LFS 对象默认保留指针，设置 `lfs: true` 后使用系统 `git-lfs` 拉取。子模块和 LFS 需要先在当前工作区在线准备。
- 默认拒绝符号链接。`symlinks: "copy"` 会将仓库内部的相对链接展开为普通文件或目录，拒绝绝对链接、越界和循环。导出的源码不包含 Git 元数据。

## 本地联调

```sh
anvix override codec ../codec
anvix override
anvix build
anvix override --remove codec
```

本地映射保存在 `.anvix/overrides.json`，不会修改 `WORKSPACE.ts` 或版本锁。下次构建使用本地目录的内容快照，跳过上游拉取和补丁。Git 工作副本包含已跟踪文件和未被忽略的新文件。普通目录会跳过 `.git`、`.anvix`、`target`、`node_modules` 和 `.venv`。本地覆盖不支持符号链接或嵌套子模块。修改工作区外的源码后重新执行构建，`watch` 不会自动监听外部目录。移除覆盖后，下一次构建或 `fetch` 恢复锁定版本。

## 编辑并推送 Git 依赖

用 `repo edit` 在独立的 Git 工作目录开发依赖。在主项目的 `.gitignore` 中加入 `/repos/tyle/`。在 `WORKSPACE.ts` 中用 `url` 指定拉取地址，用可选的 `pushUrl` 指定推送地址。省略 `pushUrl` 时，推送也使用 `url`。

```ts
import { git } from "anvix/git";

git.repository({
  name: "tyle",
  url: "https://github.com/SunDoge/tyle.git",
  pushUrl: "ssh://git@github.com/SunDoge/tyle.git",
  branch: "main",
});
```

```sh
anvix repo edit tyle
anvix repo status tyle
git -C repos/tyle remote -v
```

首次编辑会检出锁定提交，分支或标签缺少锁定记录时会先解析并写入锁文件。再次编辑会复用已有工作目录。首次创建时可用 `anvix repo edit tyle --branch fix-parser` 指定开发分支。已有工作目录可用 `git -C repos/tyle switch -c fix-parser` 创建新分支。

在 `repos/tyle` 内修改并提交。配置好 Git SSH 访问后，在工作区干净时执行 `anvix repo push tyle`，只推送当前分支到同名远端分支，不强推、不更新锁文件。上游合并后切回声明的分支，执行 `anvix repo update tyle` 快进并刷新 `anvix.lock`。本地存在上游没有的提交时会拒绝更新。标签和固定提交不支持此更新命令。

编辑会启用本地覆盖。[Cargo 路径依赖](/cargo/) 继续指向 `.anvix/external/by-name/tyle/crates/tyle`，并声明 `externalSources: ["tyle"]`。Anvix 构建时会刷新快照。修改后直接调用 Cargo 前先执行 `anvix fetch tyle`。要恢复锁定版本，执行 `anvix override --remove tyle` 和 `anvix fetch tyle`。Git 工作目录会保留。

使用完整的 Git 源码，不支持补丁、稀疏检出、子模块、符号链接和 LFS。首次检出远端仓库需要联网。锁定模式下只允许查看仓库状态。

### 积累本地提交

先在各仓库内提交修改。用 `repo pin` 锁定所有已启用的仓库，或指定一个名称。每个仓库都需要位于声明的分支上且工作区干净。命令把本地 HEAD 写入 `anvix.lock`，不生成 bundle。状态默认与本地缓存的 origin 分支比较，使用 `--fetch` 刷新。

```sh
anvix repo status tyle --fetch
anvix repo pin tyle --cargo-package tyle
git add anvix.lock Cargo.lock
git commit -m "build: pin local Tyle changes"
anvix repo publish --dry-run
```

若已有 Cargo Git 依赖，指定单个仓库名并用 `--cargo-package` 指定包名。Anvix 仅对本次 Cargo 更新设置 Git 地址映射，`Cargo.lock` 保留原地址。Cargo 可能刷新注册表索引。请一起检查两个锁文件。推送之前，其他机器也需要在本地缓存或检出目录中持有这些提交。

每批改动都可以重复上述操作。预览只读取本地 Git 数据。提交锁文件并确保各仓库干净后，`anvix repo publish` 会预检 origin 推送目标，按依赖顺序推送启用的仓库，最后推送主仓库当前分支。依赖关系来自已提交的 `anvix.lock`，包括本地中间提交。根工作区须声明其中涉及的 Git 地址。推送使用方之前，Anvix 会验证锁定提交能从读取地址获取。失败会中止后续推送，已推送的仓库保持原状，解决问题后可以重试。直接执行 Git 推送会绕过这些检查。

### 可选的离线交接

如需通过 bundle 向其他工作目录传递未推送的提交，请先保存 bundle，再使用 `repo pin` 推进锁定基线。

先在各依赖仓库中提交修改。省略名称会保存所有已启用的仓库工作目录，指定名称只保存该仓库。保存和恢复均不会自动创建提交或推送。

```sh
anvix repo status
anvix repo save
git add repo-lock/ WORKSPACE.ts anvix.lock
git diff --cached --stat
```

主仓库提交时包含清单和它引用的 bundle。在另一份工作目录执行 `anvix repo restore`，Anvix 会拉取基线、验证 BLAKE3 摘要、导入缺少的 Git 对象并启用本地覆盖，保留原始提交 SHA。增量包包含基线之后的提交历史，可能包括中途提交过的私有文件，分享前请审查。基线需保持在上游可获取。当前提交与基线相同时无需 bundle。

已有目录必须干净、分支匹配且可以快进。恢复按仓库逐个执行，失败前已恢复的仓库会保留进度，处理冲突后可以重试。再次保存不会清理旧 bundle，当前状态只需 `manifest.json` 引用的文件。

## 下载单个文件

在 `BUILD.ts` 里使用 `http.file` 保留原始字节。返回的 `Artifact` 可以直接传给其他规则，也可以用 `anvix build :runtime` 获取文件路径。

```ts title="BUILD.ts"
import { http } from "anvix/http";

const raw = http.file({
  name: "runtime",
  out: "runtime.deb",
  urls: ["https://deb.debian.org/debian/pool/main/g/gstreamer1.0/libgstreamer1.0-0_1.26.2-2_amd64.deb"],
  sha256: "08b463307fbde5496a346b1bb300b465cd22bd326f6f4634f482bf441af28a9b",
});
```

摘要和镜像顺序与 `http.archive` 相同。仅构建相关目标时下载，复用下载缓存时会重新校验。设置 `ANVIX_OFFLINE=1` 可禁止联网下载。若要解包为 SDK，参见[预编译原生依赖](/prebuilt/)。

## 使用 HTTP 压缩包

也可以把上面的 Git 声明替换为同一版本的压缩包。校验值针对下载的原始字节，重新打包后可能变化。生产构建建议固定发布资产并保留镜像。

```ts
import { workspace } from "anvix/workspace";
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
- 支持 ZIP、tar、tar.gz、tar.xz、tar.zst 和 deb。第一个 URL 不能推断格式时指定 `format`。设置 `stripPrefix` 后只保留指定目录下的内容。
- 无补丁的 HTTP 源码无需安装 Git。

## 在 BUILD.ts 引用源码

```ts
import { genRule } from "anvix/core";
import { external } from "anvix/external";

const hello = external("hello");
genRule({
  name: "readme",
  srcs: [hello.path("README")],
  tool: "cp",
  args: ["{src:0}", "{out}"],
  out: "README",
});
```

`anvix build :readme` 自动准备所选目标用到的源码。路径相对源码根目录，命令参数用 `{src:0}` 引用第一个输入。C/C++ 规则也可以在头文件和包含目录中引用源码。

```ts
import { library as ccLibrary } from "anvix/cc";
import { external } from "anvix/external";

const codec = external("codec");
ccLibrary({
  name: "codec",
  srcs: codec.glob(["src/**/*.c"], ["src/**/*_test.c"]),
  hdrs: codec.glob(["include/**/*.h"]),
  publicIncludes: [codec.path("include"), codec.root],
});
```

`path()` 和 `root` 只生成引用。`glob()` 需要读取打完补丁的文件列表，因此执行到该表达式时就会准备源码，包括 `check`、`query` 和 `plan`。默认不执行外部目录中的 `BUILD.ts`。

[Cargo 路径依赖](/cargo/) 可以通过 `externalSources` 引用源码。`anvix fetch` 会在 `.anvix/external/by-name/<name>` 准备固定路径的副本，并继续输出原始快照路径。

## 引用上游构建目标

只有信任上游构建脚本时才设置 `buildFile: true`。在 Git 或 HTTP 源码声明上启用后，可以引用该源码的根包或子包。比如上游在 `lib/BUILD.ts` 中定义了公开的 `codec` 静态库。

```ts
import { binary as ccBinary } from "anvix/cc";
import { external } from "anvix/external";

const codec = external("codec");
ccBinary({
  name: "player",
  srcs: ["main.cpp"],
  deps: [codec.target("//lib:codec")],
});
```

根包目标可写成 `codec.target(":codec")`。Anvix 按需准备外部包，检查其 TypeScript 类型和可见性。上游构建脚本中的 `//lib:codec` 从该源码的根目录解析。上游的 `WORKSPACE.ts` 不会自动合并，工具链和其他外部来源仍由主项目声明。加载目标时即使是 `check` 和 `query` 也可能拉取源码。

## 维护补丁

在独立工作副本中检出锁定的提交，修改文件并用 `git add` 暂存。在主工作区执行以下命令。

```sh
anvix patch codec ../codec --output patches/codec.patch
```

把 `patches: ["patches/codec.patch"]` 加入源码声明并提交补丁。再次修改后可以用 `--refresh` 重写已声明的补丁。

```sh
anvix patch codec ../codec --output patches/codec.patch --refresh
```

生成多层补丁时，暂存区应包含从锁定提交到当前补丁为止的全部更改。Anvix 使用临时 Git 索引计算前面几层的结果，只导出当前层的差异，并验证完整补丁栈。新补丁默认追加到已有补丁之后。输出路径应在工作区内，以 `.patch` 或 `.diff` 结尾。HTTP 来源也可以使用手工生成的补丁。

Anvix 在临时目录中按数组顺序调用系统 `git apply --no-index -p1`。应用失败时会报告文件名并丢弃未完成的快照。

```sh
anvix fetch codec                 # 验证一个来源并打印本地路径
anvix fetch                       # 预取全部外部源码
ANVIX_OFFLINE=1 anvix build :player
```

修改补丁内容或顺序会生成新的快照，可离线复用已下载的上游源码。请勿直接编辑 `.anvix/external`。运行 `anvix clean` 会清理导出的快照并保留上游 Git 缓存和已校验的压缩包。
