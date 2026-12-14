---
title: JS 与 TS 工作区
---

在仓库根目录的 `BUILD.ts` 声明一次任务。包管理器继续管理依赖安装和各包已有的 scripts。Anvix 读取 `pnpm-workspace.yaml` 的 packages 或根 `package.json` 的 workspaces，也支持单包项目。使用 `packages: ["apps/*", "packages/*", "!packages/legacy"]` 可显式选择目录。支持通过 `manager` 指定 npm、pnpm、Bun 或 Yarn。

```ts
const ws = js_workspace({globalInputs: ["tsconfig.base.json"]});
const generated = ["dist/**", ".next/**", "!.next/cache/**"] as const;

const build = ws.task("build", {
  topological: true,
  outputs: generated,
  env: ["PUBLIC_API_URL"],
});

const test = ws.task("test", {deps: [build]});
const lint = ws.task("lint", {inputs: ["src/**/*.ts", "eslint.config.mjs"]});
const dev = ws.service("dev", {deps: [build.upstream()]});
```

## 用任务对象建立依赖

任务名对应成员包的脚本名。用变量保存任务对象，可以把它传给函数，或放进其他任务的 `deps`。`build` 引用同包任务，`build.upstream()` 引用上游包的构建任务。中间包没有对应脚本时继续查找其上游。`topological: true` 等价于声明后调用 `build.dependsOn(build.upstream())`。也可用 `test.dependsOn(lint)` 追加依赖。

`deps` 还接受原生规则返回的 Artifact 或显式目标标签。TypeScript 会拒绝裸任务名字符串和作为前置依赖的常驻服务。包依赖按 dependencies、devDependencies、optionalDependencies 和 peerDependencies 中的本地包名匹配，不做版本求解。

## 选择任务和包

```sh
anvix plan build
anvix build --filter '@app/*'
anvix build //packages/ui:build
anvix build lint --since origin/main
anvix test --affected
anvix run dev
```

- `--filter` 按包名或目录 glob 筛选入口，所需的上游目标仍会构建。`--affected` 比较 Git HEAD 和工作区，包含未忽略的未跟踪文件，选中变动包和依赖它们的包。`--since REF` 改用指定版本。成员包之外的变更保守地选中全部包。请把生成目录加入 `.gitignore`。
- 默认输入是包内普通文件，排除已声明的输出、子包和构建缓存。可用 `inputs` 缩小范围。包清单、根清单、锁文件、包管理器配置、全局输入、声明的环境变量、上游结果和工具指纹参与缓存键。脚本仍继承进程环境，请声明影响结果的变量。
- 用包内相对路径声明 `outputs`，目录使用 `dist/**`，可用 `!` 排除文件。命中时校验并恢复声明的普通文件和权限，不清空目录。请避免不同任务写入同一输出。无输出的任务只缓存成功状态。需要每次执行的任务设置 `cache: false`。常驻任务使用 `ws.service()`，前台客户端并发启动选中的服务，任一退出或收到中断时停止整组服务。
- 可选的 HTTP 缓存只用于工作区脚本。设置 `ANVIX_JS_CACHE_URL` 后通过 curl 读取可信对象存储的 `ac/<key>` 清单和 `cas/<blake3>` 文件。另设 `ANVIX_JS_CACHE_WRITE=1` 才会 PUT 上传。下载会核对声明路径和文件摘要，读取失败时本地构建。只连接可信服务并确保声明的输出适合共享。此接口不读取 Turbo 配置或缓存格式。
