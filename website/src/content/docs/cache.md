---
title: 工具版本与缓存
---

- Anvix 本身使用 [固定的 nightly](https://github.com/SunDoge/anvix/blob/main/rust-toolchain.toml)，DICE 使用 [Cargo.toml](https://github.com/SunDoge/anvix/blob/main/crates/anvix/Cargo.toml) 中固定的 Buck2 Git 提交。提交 Cargo.lock 以便 CI 重现 Rust 依赖和 tsrs 版本。
- 外部工具优先使用 [WORKSPACE.ts 声明的工具链](/toolchains/)，其余从 PATH 查找。可用团队的工具管理器或固定的 CI 镜像统一编译器、.NET 和 FFmpeg。缓存包含工具文件摘要。启动器背后的版本、系统 SDK、动态库、驱动和环境未完全追踪，切换这些环境时设置新的 `ANVIX_CACHE_SALT` 或在停止构建后清理项目的 `.anvix/cache`。
- 动作缓存键包含声明的源文件和头文件的内容摘要及 Unix 权限位。只修改脚本的执行权限也会使依赖它的动作重新计算。写入缓存前，`genRule` 会再次检查声明的本地源文件。若执行期间输入发生变化，构建会报错，请在输入稳定后重试。缓存键格式已更新，升级后首次构建会重新填充受影响的缓存。外部命令仍能访问环境和文件系统，请显式声明所有输入。
- DICE 为每个标签维护输入和结果，复用共享依赖，并发计算独立目标。`watch` 使用 notify 订阅 Linux 文件事件，合并短时间内的连续变动，忽略 .git、.anvix、target 和 node_modules 下的事件。手动改动缓存或切换外部工具后请重新启动。
- Linux daemon 保留上次成功构建的输入和根目标产物。目标及顺序相同时，引擎重新检查输入和生成产物，再沿反向依赖查找需要重新求值的根目标。Cargo 等动态动作仍执行各自的检查。可在 `anvix trace json` 的 execution 阶段查看复用的根目标数量。
- 文件摘要和动作键使用 BLAKE3。SQLite 在项目的 `.anvix` 下记录设备号、inode、长度和纳秒级 mtime、ctime。只复用时间戳早于本轮构建且元数据一致的记录。daemon 使用 quick_cache 分片缓存约 16,384 条文件指纹。内存未命中时查询 SQLite，再未命中才重算。用 `ANVIX_STATS=1` 或 `anvix trace show` 查看内存和 SQLite 的命中次数，JSON 中的 `anvix.fingerprint_hits` 分别记录 memory 和 sqlite。对至少 512 个源文件的目标，daemon 并行核对元数据，只更新变动文件的摘要，最多保留 16 批。批次命中单独记入 trace。时间戳或文件通知不可靠时可用 `ANVIX_REHASH=1` 关闭这些快速路径，强制重算磁盘文件摘要。
- 本地和共享动作清单、TypeScript 编译后的模块、命令行补全索引、Cargo dep-info 记录和 daemon 消息均使用 Postcard。动作键已更新，旧结果会失效，首次构建会自动填充缓存。CLI 的 JSON 输出和追踪导出格式保持不变。
- `.anvix/cache/blake3-v1` 保存构建产物和对应的 `.postcard` 清单。Linux daemon 在内存中缓存已验证的目录树，并限制缓存规模。复用前逐项检查清单、目录和文件的元数据。任一项发生变化时，重新校验清单并扫描整个产物目录。使用 `ANVIX_REHASH=1` 可跳过元数据复用。缺失的产物会在校验 BLAKE3 摘要后恢复，并保留权限。无法恢复时，Anvix 尝试下一级缓存或重新执行动作。
- 请声明所有文件输入并保证生成过程确定。仅用于可信工程，工具能运行任意命令。当前没有操作系统沙箱或远程执行。

## 跨 Git worktree 共享

同一台机器上，同一 Git 仓库的多个 worktree 默认共享构建产物。在新的 worktree 中运行相同的构建命令即可。`RESTORE` 表示从本机恢复，用 `anvix explain //:target` 可以查看是否来自全局缓存。

- Linux 默认使用 `$XDG_CACHE_HOME/anvix/build-v1` 或 `~/.cache/anvix/build-v1`。可将 `ANVIX_CACHE_DIR` 设为工作区外的绝对目录，Anvix 会在其中创建 `build-v1` 子目录。
- 内容存储按摘要跨仓库去重。动作结果按 Git 公共目录、工作区在仓库中的相对位置、主机平台和缓存盐隔离。独立克隆可设置相同的 `ANVIX_CACHE_NAMESPACE=my-team/project` 来共享动作结果。不同项目请使用不同的命名空间。
- 非 Git 目录默认使用 `.anvix/cas/blake3`。显式指定命名空间或全局缓存目录可启用共享。使用同一显式目录且未指定命名空间的非 Git 项目共享默认命名空间。`ANVIX_CACHE_DIR=off` 关闭全局层，远程缓存独立配置。
- 并发构建按动作键加锁，每个 worktree 通过写时复制或普通复制获得独立文件。`anvix clean` 只清理当前工作区的产物和指纹，保留全局缓存及其他 worktree 的文件。
- 检测到产物包含当前工作区绝对路径时，Anvix 只为垃圾回收保留私有引用，不跨工作区复用该动作。该检查无法识别所有编码路径或未声明的输入。只在可信、可复现的项目间共享，全局存储可能包含私有文件。Cargo 的 target 目录、daemon 状态、追踪记录和 SQLite 指纹仍由各工作区独立维护。

## 全局缓存维护

在任意目录执行以下命令，统计和回收范围包括当前全局缓存中的**所有仓库**。

```sh
anvix cache stats
anvix cache gc --dry-run
anvix cache gc --max-age 14d --max-size 20GiB --dry-run
anvix cache gc --max-age 14d --max-size 20GiB
```

两条命令都支持 `--json`。统计按清单、去重后的内容文件和已校验的归档下载计算逻辑字节数。未引用文件已包含在内容文件总量内。文件系统压缩、写时复制和工作区副本会影响实际释放的磁盘空间。

手动回收会清理无效清单和未引用的内容文件。未指定限制时，还会淘汰闲置 30 天的动作和下载。`--max-age` 支持 `12h`、`7d` 等时长。单独传入 `--max-size` 时只按容量限制淘汰。两者同时指定时先清理过期项，再按最近使用时间从旧到新淘汰，直到满足容量限制。共享文件的最后一个引用消失后才会回收。最近使用时间每小时最多刷新一次。

构建时每天最多自动回收一次，闲置保留期为 30 天，未引用文件也享有该保留期。离线工作需要保留归档下载时，可以设置 `ANVIX_CACHE_AUTO_GC=0` 关闭自动回收。构建占用缓存时，手动 GC 会提示繁忙，自动 GC 会推迟执行。两者都不会清理工作区产物、Git 镜像或远程存储。

## 共享缓存

Anvix 先查工作区缓存和全局缓存，再查询显式配置的远程后端。下面的命令允许本次构建写入远程缓存。

```sh
export ANVIX_CACHE_URL="file://$HOME/.cache/anvix/my-project"
ANVIX_CACHE_WRITE=1 anvix build //website:build
```

| 后端                | ANVIX_CACHE_URL 示例                   | 说明                                 |
| ------------------- | -------------------------------------- | ------------------------------------ |
| 共享目录            | `file:///var/cache/anvix/my-project`   | 直接读取本地文件，原子写入           |
| Bazel REAPI         | `grpcs://cache.example.org/my-project` | gRPC ActionCache 和 ByteStream       |
| HTTP 对象存储       | `https://cache.example.org/my-project` | OpenDAL 读取，写入需要服务端支持 PUT |
| S3 或 Cloudflare R2 | `s3://build-cache/my-project`          | OpenDAL 原生访问，需预先创建存储桶   |

远程缓存默认只共享启用缓存的 JS 工作区任务。设置 `ANVIX_CACHE_GENRULES=1` 还会共享 genRule 的完整动作目录，包括未通过 `publish` 暴露的副产物。只对输入完整、产物不含敏感数据或工作区绝对路径的可移植规则开启。Cargo 编译、C++ 编译和任意测试进程不会自动上传。不同工程、工具环境和信任范围应使用独立前缀，工具环境变化时更新 `ANVIX_CACHE_SALT`。

在共享目录、HTTP 和 S3 后端，本地未命中时，Anvix 从 `ac/<key>` 读取清单，复用已有 CAS 文件，按需下载 `cas/<blake3>` 或 `cas/zstd/<blake3>`，验证路径、权限和摘要后才使用。下载失败或内容损坏时回退到本地执行。设置 `ANVIX_CACHE_WRITE=1` 后，新执行的动作会先上传文件，再发布清单。上传失败只发出警告。用 `anvix trace` 查看共享命中数量。

只从可信写入者控制的存储读取，摘要校验不能验证发布者身份。不要向不受信任的 PR 提供写入凭据。

### 远程压缩

HTTP、S3 和支持 Zstd 的 REAPI 服务默认使用 mzstd 等级 3。可在 `WORKSPACE.ts` 中配置后端和压缩等级。

```ts
import { workspace, cache } from "anvix/workspace";
import { s3 } from "anvix/cache/s3";
import { zstd } from "anvix/compression/zstd";

workspace({ name: "demo" });
cache({
  remote: s3({
    bucket: "anvix-cache",
    prefix: "demo",
    compression: zstd({ level: 3 }),
  }),
});
```

也可以从 `anvix/cache/http` 导入 `http`，或从 `anvix/cache/reapi` 导入 `reapi`。两者均接受 `url` 和可选的 `compression`。压缩等级可取 1 到 9，高速局域网可尝试 1。设置 `compression: false` 关闭压缩上传，仍可读取 HTTP 和 S3 已压缩的对象。

环境变量 `ANVIX_CACHE_URL` 和 `ANVIX_CACHE_ZSTD_LEVEL` 分别覆盖地址和等级，等级 0 表示关闭。写入仍需显式设置 `ANVIX_CACHE_WRITE=1`。若单独设置了 `ANVIX_JS_CACHE_URL`，JS 任务使用 `ANVIX_JS_CACHE_ZSTD_LEVEL` 和 `ANVIX_JS_CACHE_WRITE`。

上传时跳过小于 4 KiB 的文件及可识别的 gzip、ZIP、PNG 等格式。Anvix 在 `.anvix` 下逐文件暂存压缩结果，只在体积变小时上传压缩数据。本地 CAS 和 `file://` 保持原样，摘要始终按原始内容计算。新版 CLI 能读取旧清单。旧版 CLI 无法读取含压缩对象的 HTTP 和 S3 清单，混用版本时可先关闭压缩上传。

REAPI 通过 `GetCapabilities` 协商 Zstd，支持时使用 ByteStream 的 `compressed-blobs/zstd`。未声明支持或压缩传输失败时回退到普通 `blobs`。

### Bazel 远程缓存

对支持 REAPI v2 的服务，可指定 gRPC 端点和可选的实例名。例如在已启动 bazel-remote 的本机运行以下命令。

```sh
export ANVIX_CACHE_URL=grpc://127.0.0.1:9092/my-project
ANVIX_CACHE_WRITE=1 anvix build //website:build
```

`grpc://` 使用明文连接，`grpcs://` 使用 TLS 和系统信任根。Anvix 通过 ByteStream 流式传输 SHA-256 内容寻址的文件，并使用 ActionCache 读写 ActionResult。Anvix 的清单放在 ActionResult 的标准输出字段，下载后还会检查本地 BLAKE3 摘要。动作键包含 Anvix 专用标识，因此可以共享同一套缓存服务和相同文件的存储空间，但不会直接命中 Bazel 的构建动作。当前仅支持缓存读写，未实现远程执行或凭据配置。

### S3 和 Cloudflare R2

在环境中提供 `AWS_ACCESS_KEY_ID` 和 `AWS_SECRET_ACCESS_KEY`。使用临时凭据时一并设置 `AWS_SESSION_TOKEN`。不要把密钥写入缓存 URL 或构建脚本。

```sh
# AWS S3，替换为自己的存储桶、项目名和区域
export ANVIX_CACHE_URL=s3://build-cache/my-project
export AWS_REGION=us-east-1
ANVIX_CACHE_WRITE=1 anvix build //website:build
```

对 Cloudflare R2，使用该桶的 S3 API 端点，并把区域设为 `auto`。下面假定 `CLOUDFLARE_ACCOUNT_ID` 已设置。

```sh
export ANVIX_CACHE_URL=s3://build-cache/my-project
export AWS_ENDPOINT_URL_S3="https://${CLOUDFLARE_ACCOUNT_ID}.r2.cloudflarestorage.com"
export AWS_REGION=auto
anvix build //website:build
```

从旧配置迁移时，把 `rclone://team/build-cache/my-project` 改为 `s3://build-cache/my-project`，为对应的存储服务设置端点、区域和凭据。Anvix 不再读取 rclone 配置。桶、前缀和动作键保持一致时，已有对象仍可复用。HTTP 和 S3 传输均在 CLI 进程内完成，不需要安装 curl 或 rclone。HTTPS 连接使用 rustls 和 AWS-LC，由系统信任库验证服务器证书。

## 为 Cargo 提供原生 SDK

从 `anvix/platform` 导入 `host`，通过 `host.os` 和 `host.arch` 选择宿主平台的依赖，例如 Linux x86_64 对应 `linux` 和 `x86_64`。操作系统和架构参与 genRule 缓存键。参数和环境变量未使用 `{profile}` 或 `{configuration}` 时，genRule 在 Debug 和 Release 之间共享结果。

Cargo 规则和命令规则都支持 env。使用 `{dep:0}` 引用第一个依赖的文件，`{depdir:0}` 引用该文件所在目录。例如，假设 `:sdk` 声明的主产物为 sdk/ready，安装目录中还有 lib/pkgconfig，可以写成以下形式。

```ts
import { commandRun } from "anvix/core";
import { binary as cargoBinary, test as cargoTest } from "anvix/cargo";
const deps = [":sdk"] as const;
const env = {
  PKG_CONFIG_PATH: "{depdir:0}/lib/pkgconfig",
  LD_LIBRARY_PATH: "{depdir:0}/lib",
  CARGO_TARGET_DIR: ".anvix/cargo",
};
cargoBinary({ name: "app", deps, env, locked: true });
cargoTest({ name: "unit", deps, env, locked: true });
commandRun({ name: "cargo", tool: "cargo", args: [], deps, env });
```

env 只传给相应子进程。若程序离开构建环境后仍需要动态库，应在构建时写入运行时搜索路径，或通过 commandRun 指定启动环境。

如果 SDK 脚本会生成日志或临时标记，可以在 genRule 上指定 `publish: ["include", "lib"]`。这些路径相对于主产物所在目录，例如主产物为 `sdk/ready` 时，会发布 `sdk/ready`、`sdk/include` 和 `sdk/lib`。声明的路径必须有文件，记得包含运行或打包所需的许可证等配套文件。未指定 publish 或传入空数组时，保持原有行为。

Anvix 仍按输入变化重跑脚本。发布目录的路径只取决于标签、主产物路径及对外文件的相对路径、内容和权限。修改未发布的日志不会改变下游的 PKG_CONFIG_PATH，修改已发布的头文件或库会生成新目录。第一次开启 publish 会切换路径，可能触发一次下游重建。

Cargo 可执行文件和库、uv wheel 以及文件资源生成快照时优先使用写时复制，不支持时回退到普通复制。在 Btrfs 上，本轮构建期间更新且至少 64 MiB 的文件使用 1 MiB 缓冲区复制，避免克隆时等待脏数据落盘，代价是可能增加写入量和磁盘占用。用源文件摘要生成快照清单，并检查复制前后的文件元数据。后续缓存命中时仍会核对产物，避免复用被改动的文件。
