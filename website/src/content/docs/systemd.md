---
title: systemd 服务
---

从 `anvix/systemd` 导入 `service` 生成 Linux 服务文件。构建主机无需安装 systemd。普通 service 规则只生成文件，安装和启动由独立的部署步骤负责。

## 部署 Lisette 服务到一台 Linux 主机

用 `deployment()` 把一个可独立运行的二进制 Artifact 和一个 systemd 服务关联起来。`build` 只构建程序并生成 unit。只有显式运行 `anvix deploy` 才会切换版本、重启服务。下面的 Lisette 程序通过第一个参数选择角色，两个实例各自提供 HTTP 健康检查。

```ts title="BUILD.ts"
import { lisette } from "anvix/lisette";
import { deployment } from "anvix/systemd";

const binary = lisette.binary({
  name: "monitor",
  env: { CGO_ENABLED: "0" },
  goFlags: ["-trimpath"],
});

for (const [name, port] of [["collector", 9101], ["reporter", 9102]] as const) {
  deployment({
    name,
    binary,
    scope: "system",
    user: "monitor",
    directory: `/opt/monitor/${name}`,
    args: [name, "--port", String(port)],
    environmentFile: `/etc/monitor/${name}.env`,
    restart: "on-failure",
    restartSec: 3,
    wantedBy: ["multi-user.target"],
    enable: true,
    healthCheck: { port, path: "/health", attempts: 10 },
  });
}
```

```sh
anvix deploy --host my-vps --dry-run :all
anvix deploy --host my-vps --target x86_64-unknown-linux-gnu :collector :reporter
anvix deploy --host my-vps --rollback :collector
anvix deploy --local --dry-run :collector
```

- 用 `--local` 部署到本机，或用 `--host` 指定 SSH 配置别名或 `user@host`。必须提供标签。`:all` 只选当前包中的部署目标。可用 `//...` 跨包选择。需要控制更新顺序时显式列出标签。
- `--dry-run` 分析配置并打印计划，不编译应用、不连接目标机。它不会检查目标机权限、文件或端口。用 `--target aarch64-unknown-linux-gnu` 构建 ARM64 版本。Anvix 将它转换为 Lisette 的 `linux/arm64`。
- 提前准备服务账户、工作目录和环境文件。不要把密钥写入 BUILD.ts。部署目录必须是专用的绝对路径，首次部署时为空或不存在。每个路径段支持字母、数字、点、加减号和下划线，不允许符号链接。持久化数据放在版本目录之外。
- 目标机需要 Linux、systemd、Bash、GNU tar、coreutils、findutils 和 flock，启用 HTTP 检查时还需要 curl。远程部署使用非交互式 SSH，无需目标机安装 Anvix。部署账户需要有目标目录和 systemd 的管理权限，Anvix 不会自动提权。系统级 unit 链接在 `/etc/systemd/system`。用户级服务使用 `scope: "user"`，省略 `user`，使用用户可写目录和 `default.target`，并确保登录环境能访问 `systemctl --user`。

### 版本和失败恢复

所有选中目标先完成构建，再逐个部署。每个服务的 `releases/<SHA-256>` 保存程序、unit 和检查配置。主机已有对应版本时会校验内容并跳过上传。Anvix 原子替换 `current` 链接，服务入口为 `<directory>/current/app`。已有版本健康且内容相同时不会重启。Anvix 拒绝覆盖其他管理器安装的同名 unit。

启动后检查 systemd 活跃状态。配置 `healthCheck` 后还要求 `http://127.0.0.1:<port>/<path>` 返回 2xx。每次请求限时两秒，重试间隔一秒，默认最多检查十次。`enable: true` 在检查成功后启用开机启动，需提供 `wantedBy`。省略或关闭此选项不会禁用已启用的服务。

激活失败时恢复当前服务的旧版本。首次部署失败时撤销新建的 unit 链接。后续服务停止部署，前面已成功的服务保持原状。`--rollback` 使用当前声明定位目标，校验并切回 `previous`，无需重新构建。默认保留全部历史版本，外部配置文件和数据库不随版本回滚。

### 公开资源与凭据

```ts title="BUILD.ts"
import { glob } from "anvix/core";
import { lisette } from "anvix/lisette";
import { credential, deployment } from "anvix/systemd";

deployment({
  name: "api",
  binary: lisette.binary({ name: "server" }),
  scope: "system",
  user: "api",
  directory: "/opt/api",
  workingDirectory: "/opt/api/current",
  files: {
    "config.toml": "config.public.toml",
    ...Object.fromEntries(glob(["static/**"]).map(path => [path, path])),
  },
  credentials: { token: "/etc/api/token" },
  args: ["--config", "config.toml", "--token-file", credential("token")],
  retain: 3,
});
```

`files` 的键是相对 `current/` 的目标路径，值是普通文件或生成的 Artifact。修改公开文件会产生新版本，回滚时文件和程序一起恢复。文件会进入缓存，部署权限为 0644，请勿包含密钥。

在目标机上准备好 `/etc/api/token`。unit 通过 `LoadCredential` 引用它。启动时 systemd 将 `credential("token")` 对应的参数展开为服务凭据目录下的文件路径。Anvix 不读取密钥内容。轮换密钥后显式重启服务。

### 管理已部署的服务

```sh
anvix status --host my-vps :api
anvix logs --host my-vps -n 50 -f :api
anvix stop --host my-vps :api
anvix start --host my-vps :api
anvix restart --host my-vps :api
anvix history --host my-vps :api
anvix rollback --host my-vps :api
```

这些命令读取部署声明，无需重新构建。本机操作改用 `--local`。日志默认显示最近 100 行，`-f` 每次只能跟随一个目标。`history` 显示 UTC 时间，标记当前版本和上一版本。`rollback` 切换到上一版本。

`retain` 最小为 2。部署成功后保留当前版本和上一版本，超出上限的旧版本通过校验后才会删除。省略时不清理。

## 将多个服务和程序一起打包

假设项目里有可执行文件 `demo`，目标机已经准备好 `demo` 用户、工作目录和环境文件。也可以把 `files` 中的源文件 `"demo"` 换成二进制构建规则返回的 Artifact。`executable` 始终填写程序在目标机上的绝对路径。

```ts title="BUILD.ts"
import { service } from "anvix/systemd";
import { archive } from "anvix/package";

const worker = service({
  name: "worker-unit",
  out: "demo-worker.service",
  scope: "system",
  user: "demo",
  executable: "/usr/local/bin/demo",
  args: ["worker", "--port", "9000"],
  workingDirectory: "/var/lib/demo",
  environmentFile: "/etc/demo/worker.env",
  restart: "on-failure",
  restartSec: 3,
  memoryMax: "128M",
  cpuQuotaPercent: 50,
  noNewPrivileges: true,
  privateTmp: true,
  protectSystem: "strict",
  wantedBy: ["multi-user.target"],
  package: true,
});

const api = service({
  name: "api",
  scope: "system",
  user: "demo",
  executable: "/usr/local/bin/demo",
  args: ["api"],
  after: [worker.unit],
  requires: [worker.unit],
  wantedBy: ["multi-user.target"],
});

archive({
  name: "release",
  files: {
    "usr/local/bin/demo": "demo",
    [`usr/lib/systemd/system/${worker.unit}`]: worker,
    [`usr/lib/systemd/system/${api.unit}`]: api,
  },
});
```

```sh
anvix build :api
anvix package :worker-unit
anvix package :release
```

- `build :api` 生成 `api.service`。默认文件名为 `<name>.service`，可用 `out` 修改。
- `package :worker-unit` 导出 `dist/demo-worker.service` 和校验文件。只有单独导出时才需要 `package: true`。
- `package :release` 将两个 unit 和程序一起归档。将服务 Artifact 传给 `files` 会创建构建依赖。`worker.unit` 只是安装后的文件名，供 systemd 的 `after`、`requires` 和 `wants` 引用。启动顺序不保证应用已经可以接收请求。

## 用户服务

系统级服务要求显式指定 `user`。用户级服务使用当前用户的服务管理器，不能再指定 `user` 或 `group`。下面用一个立即退出的程序演示如何验证用户服务。

```ts
import { service } from "anvix/systemd";

service({
  name: "sync",
  scope: "user",
  executable: "/usr/bin/true",
  type: "oneshot",
  wantedBy: ["default.target"],
  package: true,
});
```

```sh
anvix package :sync
systemd-analyze --user verify dist/sync.service
```

默认类型是 `exec`。还支持 `simple`、`notify` 和 `oneshot`。省略 `wantedBy` 时不会生成 `[Install]`。用 `systemd-analyze verify` 验证系统级 unit，验证主机需要具备相应的程序和依赖。

`args` 中的字符串按字面量传递，空格、美元符号和百分号原样传递。不要在 `environment` 中写入密钥，配置会进入构建计划、缓存和导出文件。可用 `environmentFile` 引用在目标机上单独管理的文件。
