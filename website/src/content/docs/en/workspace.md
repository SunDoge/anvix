---
title: JS and TS workspaces
---

## Manage members with Anvix

List members and pin [toolchains](/en/toolchains/) in the root `WORKSPACE.ts`. Each package below has its own `package.json` and `bun.lock`. Neither file is required at the root.

```ts
import { workspace } from "anvix/workspace";
import { bun } from "anvix/bun";

workspace({ name: "anvix", members: ["website", "benchmarks"] });
bun.toolchain({ version: "1.4.5" });
```

Use variables in `website/BUILD.ts` to connect scripts within a package. Every task must match a script in `package.json`.

```ts
import { bun } from "anvix/bun";

const docs = bun.project();
const inputs = ["src/**/*", "public/**/*", "astro.config.ts", "tsconfig.json"];
const check = docs.task("check", { inputs });
const build = docs.task("build", { inputs, deps: [check], outputs: ["dist/**"] });
docs.service("dev");
docs.service("preview", { deps: [build] });
```

`anvix build //website:build` prepares just the site's dependencies, checks types and builds the site. Each request runs `bun install --frozen-lockfile` once per selected Bun package, restoring deleted dependencies even on cache hits. Missing or inconsistent locks fail. Regenerate and commit each changed package's lockfile. By default scripts run with `bun --bun run`.

Without a target, `anvix build` includes the root and declared members. Use explicit member directory names or `//...` for recursive selection. `WORKSPACE.ts` and package `BUILD.ts` files execute separately with strict type checks. Share code through rule modules.

## Existing package manager workspaces

Declare tasks once in the root `BUILD.ts`. Keep dependency installation and scripts with your package manager. Anvix reads `packages` from `pnpm-workspace.yaml` or `workspaces` from the root `package.json` and supports single packages. Select directories explicitly with `packages: ["apps/*", "packages/*", "!packages/legacy"]`. Set `manager` to npm, pnpm, Bun or Yarn.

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

## Connect task objects

Task names match member scripts. Store task objects in variables, pass them to functions or put them in `deps`. `build` refers to the current package and `build.upstream()` to upstream builds. Traversal continues through packages missing that script. `topological: true` is equivalent to calling `build.dependsOn(build.upstream())` after declaration. Append dependencies with `test.dependsOn(lint)`.

`deps` also accepts artifacts from native rules and explicit labels. TypeScript rejects bare task names and persistent services as prerequisites. Local package names match entries in `dependencies`, `devDependencies`, `optionalDependencies` and `peerDependencies` without version resolution.

## Select tasks and packages

```sh
anvix plan build
anvix build --filter '@app/*'
anvix build //packages/ui:build
anvix build lint --since origin/main
anvix test --affected
anvix run dev
```

- `--filter` selects roots by package name or directory glob and retains prerequisites. `--affected` compares Git HEAD with the workspace, including non-ignored untracked files, selecting changed packages and their dependents. Use `--since REF` for a different base. Changes outside members conservatively select all packages. Ignore generated directories in Git.
- Default inputs are regular package files excluding declared outputs, subpackages and caches. Narrow them with `inputs`. Cache keys include package and root manifests, locks, package manager configuration, global inputs, declared environment variables, upstream results and tool fingerprints. Scripts inherit the process environment. Declare variables that affect results.
- Declare package-relative `outputs` with patterns such as `dist/**` and exclusions starting with `!`. Hits verify and restore regular files and permissions without clearing directories. Avoid overlapping outputs. Tasks without outputs cache success only. Set `cache: false` to always run. Use `ws.service()` for persistent tasks. The foreground client starts selected services concurrently and stops the group on interruption or when any service exits.
- Scripts support [shared directory, HTTP and S3/R2 caches](/en/cache/#shared-cache). JS-specific `ANVIX_JS_CACHE_URL` and `ANVIX_JS_CACHE_WRITE=1` take precedence over common settings.

## Import package scripts

Keep `package.json` unchanged for CI. Both `bun.project()` and `jsWorkspace()` accept a `script` key on tasks and services. A name like `build:crypto` maps to a legal label such as `:build-crypto`. Without `script`, the task name is the script key.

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

Set `parse: true` on a task to inspect its argument vectors with `anvix plan :check`. For example, `bun run i18n && svelte-kit sync && svelte-check --tsconfig ./tsconfig.json` expands the local `i18n` script first. Anvix executes the commands in order, stopping at the first failure. Analysis never executes the commands. Changes to nested scripts invalidate the task through `package.json`.

Imported commands use direct process execution and package-local `node_modules/.bin` search paths. Quotes and escapes are supported. A nested `bun run NAME`, `npm run NAME`, `pnpm run NAME` or `yarn run NAME` must reference a script without extra arguments. Missing scripts, cycles, lifecycle hooks, pipes, redirects and shell expansions produce diagnostics. Omit `parse` for shell syntax, package-manager lifecycle environments or runner-specific behavior. Services always use the runner.

## Order-only prerequisites

Alternatively, define commands directly in a separate BUILD.ts. A `toolBuild` without `out` returns a step. Use `after` to require its successful completion.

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

Run `anvix build :check`. Command rules and workspace tasks accept step references or labels such as `after: [":sync"]`. Sibling prerequisites may run concurrently. Chain them as above for strict ordering. Steps run even when a downstream task hits its cache. They occupy no `{dep:N}` slot and communicate no content digest. Use declared artifact dependencies for data needed by cached tasks.
