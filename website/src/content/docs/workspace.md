---
title: JS 与 TS 工作区
---

## 由 Anvix 管理成员

在根目录的 `WORKSPACE.ts` 列出成员目录并固定 [工具链](/toolchains/)。下面的两个包各自维护 `package.json` 和 `bun.lock`，根目录无需这两个文件。

```ts
import { workspace } from "anvix/workspace";
import { bun } from "anvix/bun";

workspace({ name: "anvix", members: ["website", "benchmarks"] });
bun.toolchain({ version: "1.4.5" });
```

在 `website/BUILD.ts` 中用变量连接同一个包的脚本。每个任务名都要对应 `package.json` 中的一个 script。

```ts
import { bun } from "anvix/bun";

const docs = bun.project();
const inputs = ["src/**/*", "public/**/*", "astro.config.ts", "tsconfig.json"];
const check = docs.task("check", { inputs });
const build = docs.task("build", { inputs, deps: [check], outputs: ["dist/**"] });
docs.service("dev");
docs.service("preview", { deps: [build] });
```

运行 `anvix build //website:build` 时，Anvix 只准备站点的依赖，再按顺序检查类型、生成站点。每次请求对选中的每个 Bun 包执行一次 `bun install --frozen-lockfile`，即使任务命中缓存也能补回已删除的依赖。锁文件缺失或与清单不一致会报错。更新依赖时请在包目录中生成并提交新的锁文件。脚本默认使用 `bun --bun run` 执行。

不指定目标的 `anvix build` 会包含根包和声明的成员。成员使用明确的目录名，递归选择目标仍可用 `//...`。`WORKSPACE.ts` 和各包的 `BUILD.ts` 分别执行并接受严格类型检查，跨文件共享代码可放在规则模块中。

## 使用已有的包管理器工作区

已有项目可以继续在仓库根目录的 `BUILD.ts` 声明一次任务。包管理器继续管理依赖安装和各包已有的 scripts。Anvix 读取 `pnpm-workspace.yaml` 的 packages 或根 `package.json` 的 workspaces，也支持单包项目。使用 `packages: ["apps/*", "packages/*", "!packages/legacy"]` 可显式选择目录。支持通过 `manager` 指定 npm、pnpm、Bun 或 Yarn。

```ts
import { jsWorkspace } from "anvix/workspace";
const ws = jsWorkspace({ globalInputs: ["tsconfig.base.json"] });
const generated = ["dist/**", ".next/**", "!.next/cache/**"] as const;

const build = ws.task("build", {
  topological: true,
  outputs: generated,
  env: ["PUBLIC_API_URL"],
});

const test = ws.task("test", { deps: [build] });
const lint = ws.task("lint", { inputs: ["src/**/*.ts", "eslint.config.mjs"] });
const dev = ws.service("dev", { deps: [build.upstream()] });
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
- 工作区脚本支持[共享目录、HTTP 和 S3/R2 缓存](/cache/#共享缓存)。原有的 `ANVIX_JS_CACHE_URL` 和 `ANVIX_JS_CACHE_WRITE=1` 仍可为 JS 单独指定缓存，优先于通用配置。

## 导入 package.json 脚本

CI 可以继续使用原来的 `package.json`。`bun.project()` 和 `jsWorkspace()` 的任务及服务均支持 `script`，可将 `build:crypto` 等脚本名映射为合法的 `:build-crypto` 标签。省略 `script` 时使用目标名。

```ts
import { bun } from "anvix/bun";

const web = bun.project();
const check = web.task("check", { parse: true, inputs: ["src/**", "tsconfig.json"] });
web.task("build-crypto", {
  script: "build:crypto",
  parse: true,
  deps: [check],
  inputs: ["src/**", "vite.config.ts"],
  outputs: ["dist/**"],
});
web.service("preview", { script: "dev:crypto" });
```

任务指定 `parse: true` 后，运行 `anvix plan :check` 可以查看展开后的命令和参数。例如 `bun run i18n && svelte-kit sync && svelte-check --tsconfig ./tsconfig.json` 会先展开本包的 `i18n` 脚本。分析阶段不执行命令。构建时按顺序执行，第一条失败的命令会阻止后续命令执行。修改嵌套脚本会通过 `package.json` 使任务缓存失效。

导入模式直接启动进程，优先从包的 `node_modules/.bin` 查找工具。支持引号和转义。嵌套的 `bun run NAME`、`npm run NAME`、`pnpm run NAME`、`yarn run NAME` 必须引用本包脚本且不带额外参数。缺失脚本、循环引用、生命周期钩子、管道、重定向和 shell 展开会报错。依赖 shell 语法、生命周期环境或包管理器特有行为时，省略 `parse`，交给原运行器。服务始终使用原运行器。

## 仅要求成功顺序的依赖

也可以在另一份 BUILD.ts 中直接定义命令链。未指定 `out` 的 `toolBuild` 返回一个步骤。使用 `after` 要求该步骤先执行成功。

```ts
import { toolBuild } from "anvix/core";

const i18n = toolBuild({ name: "i18n", tool: "bun", args: ["tools/i18n.ts"] });
const sync = toolBuild({
  name: "sync", tool: "bun", args: ["run", "svelte-kit", "sync"], after: [i18n],
});
toolBuild({
  name: "check", tool: "bun", args: ["run", "svelte-check"], after: [sync],
});
```

运行 `anvix build :check`。命令规则和工作区任务可传入步骤变量或标签，例如 `after: [":sync"]`。同一列表内的步骤可并行，严格串行时请像示例这样逐层声明。下游任务命中缓存时，前置步骤仍会执行。它们不占用 `{dep:N}` 槽位，也不提供内容摘要。缓存任务需要读取上游产物时，请使用显式产物依赖。
