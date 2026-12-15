type PackageManager = "npm" | "pnpm" | "bun" | "deno";
function packageScript({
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
interface JsWorkspaceOptions {
  manager?: "npm" | "pnpm" | "bun" | "yarn";
  packages?: readonly string[];
  globalInputs?: readonly string[];
}

interface UpstreamTask {
  readonly upstreamOf: WorkspaceTask;
}
type WorkspaceDependency = WorkspaceTask | UpstreamTask | Dependency;
interface WorkspaceService {
  readonly name: string;
  dependsOn(...deps: WorkspaceDependency[]): this;
}
interface WorkspaceTask extends WorkspaceService {
  upstream(): UpstreamTask;
}

interface WorkspaceTaskOptions extends Pick<Target, "visibility"> {
  deps?: readonly WorkspaceDependency[];
  topological?: boolean;
  inputs?: readonly string[];
  outputs?: readonly string[];
  env?: readonly string[];
  cache?: boolean;
}
interface JsWorkspace {
  task(name: string, options?: WorkspaceTaskOptions): WorkspaceTask;
  service(
    name: string,
    options?: Pick<WorkspaceTaskOptions, "deps" | "visibility">,
  ): WorkspaceService;
}

const __workspaces: Array<() => void> = [];
function __finishWorkspaces(): void {
  for (const emit of __workspaces) emit();
}

function jsWorkspace(options: JsWorkspaceOptions = {}): JsWorkspace {
  return __jsWorkspace(options, false);
}

function __jsWorkspace(options: JsWorkspaceOptions, project: boolean): JsWorkspace {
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
    const { deps = [], topological, ...rest } = config;
    const dependsOn = deps.map(resolve);
    if (topological) dependsOn.push("^" + name);
    tasks.set(name, { ...rest, dependsOn, persistent });
    return {
      name,
      dependsOn<T>(this: T, ...extra: WorkspaceDependency[]): T {
        dependsOn.push(...extra.map(resolve));
        return this;
      },
    };
  }

  __workspaces.push(() =>
    __emit({
      ...options,
      project,
      visibility: __visibility,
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
interface WorkspaceOptions {
  readonly name: string;
  readonly members?: readonly string[];
}

function workspace(options: WorkspaceOptions): void {
  __emit({ ...options, kind: "workspace" });
}

type ZstdLevel = 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9;
declare const __remoteBrand: unique symbol;
interface RemoteCacheOptions {
  readonly compression?: false | { readonly kind: "zstd"; readonly level: ZstdLevel };
}
function __remoteCache(url: string, compression: RemoteCacheOptions["compression"]) {
  return { url, level: compression === false ? 0 : (compression?.level ?? 3) } as {
    readonly url: string;
    readonly level: number;
    readonly [__remoteBrand]: true;
  };
}
function cache({ remote }: { remote: ReturnType<typeof __remoteCache> }): void {
  __emit({ kind: "cache", remote });
}
