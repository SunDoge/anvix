import type { NpmDependency } from "anvix/npm";
import {
  commandRun,
  commandTest,
  toolBuild,
  defaultVisibility,
  prerequisite,
  type Prerequisite,
  type Dependency,
  type Target,
} from "anvix/core";
import { emit } from "anvix/internal";

export type PackageManager = "npm" | "pnpm" | "bun" | "deno";
export function packageScript({
  manager,
  script,
  mode,
  ...target
}: Target & {
  manager: PackageManager;
  script: string;
  mode: "build" | "run" | "test";
}): void {
  const options = { ...target, tool: manager, args: [manager === "deno" ? "task" : "run", script] };
  if (mode === "test") commandTest(options);
  else if (mode === "run")
    commandRun({ ...options, args: [...options.args, ...(manager === "npm" ? ["--"] : [])] });
  else toolBuild(options);
}

// A workspace task identifies one script across all member packages.
// Keep references as objects until the entire build module has evaluated.
export interface JsWorkspaceOptions {
  manager?: "npm" | "pnpm" | "bun" | "yarn";
  packages?: readonly string[];
  globalInputs?: readonly string[];
}

export interface UpstreamTask {
  readonly upstreamOf: WorkspaceTask;
}
export type WorkspaceDependency = WorkspaceTask | UpstreamTask | Dependency;
export interface WorkspaceService {
  readonly name: string;
  dependsOn(...deps: WorkspaceDependency[]): this;
}
export interface WorkspaceTask extends WorkspaceService {
  upstream(): UpstreamTask;
}

export interface WorkspaceTaskOptions extends Pick<Target, "visibility"> {
  /** Original package.json key. Defaults to the Anvix task name. */
  script?: string;
  /** Import simple commands and && chains without invoking a shell. */
  parse?: boolean;
  after?: readonly Prerequisite[];
  deps?: readonly WorkspaceDependency[];
  topological?: boolean;
  inputs?: readonly string[];
  outputs?: readonly string[];
  env?: readonly string[];
  cache?: boolean;
}
export interface JsWorkspace {
  task(name: string, options?: WorkspaceTaskOptions): WorkspaceTask;
  service(
    name: string,
    options?: Pick<WorkspaceTaskOptions, "deps" | "visibility" | "script" | "after">,
  ): WorkspaceService;
}

import { config } from "anvix/platform";
const queues = new WeakMap<object, Array<() => void>>();
function pending() {
  let queue = queues.get(config);
  if (!queue) queues.set(config, (queue = []));
  return queue;
}
export function finishWorkspaces() {
  for (const emit of pending()) emit();
}
export function jsWorkspace(options: JsWorkspaceOptions = {}): JsWorkspace {
  return createWorkspace(options, false);
}

export function createWorkspace(options: JsWorkspaceOptions, project: boolean): JsWorkspace {
  const tasks = new Map<string, object>();
  const refs = new Map<WorkspaceTask | UpstreamTask, string>();

  function resolve(dep: WorkspaceDependency): string {
    if (typeof dep === "string") return dep;
    if ("label" in dep) return dep.label;
    const ref = refs.get(dep);
    if (ref === undefined) throw Error("task belongs to another workspace");
    return ref;
  }

  function declare(name: string, config: WorkspaceTaskOptions, persistent: boolean) {
    if (tasks.has(name)) throw Error("duplicate workspace task " + name);
    const { deps = [], after, topological, ...rest } = config;
    const dependsOn = deps.map(resolve);
    if (topological) dependsOn.push("^" + name);
    tasks.set(name, { ...rest, after: after?.map(prerequisite), dependsOn, persistent });
    return {
      name,
      dependsOn<T>(this: T, ...extra: WorkspaceDependency[]): T {
        dependsOn.push(...extra.map(resolve));
        return this;
      },
    };
  }

  pending().push(() =>
    emit({
      ...options,
      project,
      visibility: defaultVisibility(),
      kind: "js_workspace",
      name: "__js",
      tasks: Object.fromEntries(tasks),
    }),
  );
  return {
    task(name, config = {}) {
      const task: WorkspaceTask = {
        ...declare(name, config, false),
        upstream() {
          return upstream;
        },
      };
      const upstream: UpstreamTask = { upstreamOf: task };
      refs.set(task, name);
      refs.set(upstream, "^" + name);
      return task;
    },
    service(name, config = {}) {
      return declare(name, config, true);
    },
  };
}

// Workspace declarations are evaluated once, separately from package rules.
export interface WorkspaceOptions {
  readonly name: string;
  readonly members?: readonly string[];
  readonly dependencies?: readonly NpmDependency[];
}

export function workspace(options: WorkspaceOptions): void {
  emit({ ...options, kind: "workspace" });
}

export type ZstdLevel = 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9;
export interface RemoteCacheOptions {
  readonly compression?: false | { readonly kind: "zstd"; readonly level: ZstdLevel };
}
export function remoteCache(url: string, compression: RemoteCacheOptions["compression"]) {
  return { url, level: compression === false ? 0 : (compression?.level ?? 3) } as {
    readonly url: string;
    readonly level: number;
    readonly __remoteBrand: unique symbol;
  };
}
export function cache({ remote }: { remote: ReturnType<typeof remoteCache> }): void {
  emit({ kind: "cache", remote });
}
