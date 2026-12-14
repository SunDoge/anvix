// Evaluated as a global script before BUILD.ts. Only these two primitives
// cross the QuickJS boundary. Rules describe work and cannot execute tools.
declare const __target: string | undefined;
declare const __host: {readonly os: string; readonly arch: string};
declare function __emit(value: object): void;
declare function __glob(include: readonly string[], exclude: readonly string[]): string[];

type Label = `:${string}` | `//${string}:${string}`;
interface Artifact { readonly label: Label }
type Dependency = Label | Artifact;
type Provider<T extends object> = Artifact & Readonly<T>;

interface Target {
  name: string;
  srcs?: readonly string[];
  deps?: readonly Dependency[];
}
interface CcTarget extends Target {
  clang?: boolean;
  srcs: readonly string[];
  hdrs?: readonly string[];
  includes?: readonly string[];
  publicIncludes?: readonly string[];
  flags?: readonly string[];
  linkFlags?: readonly string[];
  standard?: string;
}
interface OutputFile { readonly path: string }
interface Action extends Target {
  tool: string | Artifact;
  args: readonly (string | Artifact | OutputFile)[];
  out: string | OutputFile;
  env?: Readonly<Record<string, string>>;
}
interface UvProject {
  project?: string;
  package?: string;
}
interface UvEnvironment extends UvProject {
  locked?: boolean;
  extras?: readonly string[];
  groups?: readonly string[];
}
function uv_workspace(options: Omit<UvEnvironment, "package"> = {}): void {
  emitTarget("uv_workspace", {...options, name: "__uv"});
}
function uv_wheel(options: Target & UvProject) { return emitTarget("uv_wheel", options); }
function uv_sync(options: Target & UvEnvironment): void { emitTarget("uv_sync", options); }
function uv_run(options: Target & UvEnvironment & {args: readonly [string, ...string[]]}): void {
  emitTarget("uv_run", options);
}
function uv_test(options: Target & UvEnvironment & {args?: readonly string[]}): void {
  emitTarget("uv_test", options);
}

interface CargoOptions {
  env?: Readonly<Record<string,string>>;
  manifest?: string;
  package?: string;
  locked?: boolean;
  features?: readonly string[];
  allFeatures?: boolean;
  noDefaultFeatures?: boolean;
  profile?: string;
  target?: string;
}
interface CargoBinary extends Target, CargoOptions { bin?: string }

function glob(include: readonly string[], exclude: readonly string[] = []): string[] {
  return __glob(include, exclude);
}

function emitTarget(kind: string, target: Target): Artifact {
  const deps = (target.deps ?? []).map(dep => typeof dep === "string" ? dep : dep.label);
  __emit({ ...target, kind, deps });
  return { label: `:${target.name}` };
}

function cc_binary(options: CcTarget) { return emitTarget("cc_binary", options); }
function cc_library(options: CcTarget) { return emitTarget("cc_library", options); }
function cc_shared(options: CcTarget) { return emitTarget("cc_shared", options); }
function cc_test(options: CcTarget) { return emitTarget("cc_test", options); }
function cargo_workspace(options: Omit<CargoOptions, "package"> = {}): void {
  emitTarget("cargo_workspace", {...options, name: "__cargo"});
}
function cargo_library(options: Target & CargoOptions) { return emitTarget("cargo_library", options); }
function cargo_test(options: Target & CargoOptions & {test?: string}): void { emitTarget("cargo_test", options); }
function cargo_binary(options: CargoBinary) { return emitTarget("cargo_binary", options); }

function command(kind: string, options: Omit<Action, "out"> & {out?: string | OutputFile}) {
  const {tool, args, out, ...rest} = options;
  const deps = [...(options.deps ?? [])];
  const reference = (artifact: Artifact) => {
    deps.push(artifact);
    return `{dep:${deps.length - 1}}`;
  };
  const lowered = {
    ...rest,
    tool: typeof tool === "string" ? tool : reference(tool),
    args: args.map(arg => {
      if (typeof arg === "string") return arg;
      if ("label" in arg) return reference(arg);
      if (arg !== out) throw Error("output must be declared by this action");
      return "{out}";
    }),
    out: typeof out === "string" ? out : out?.path,
    deps,
  };
  return emitTarget(kind, lowered);
}
function genrule(options: Action & {publish?: readonly string[]}) { return command("genrule", options); }
function command_test(options: Omit<Action, "out"> & {manual?: boolean}) { return command("command_test", options); }

interface RuleContext {
  declareFile(path: string): OutputFile;
  actions: { run(action: Omit<Action,"name"> & {name?:string}): Artifact };
}

// Intermediate actions get distinct labels. The primary action uses the
// caller's target name, which can then be referenced across package boundaries.
function rule<Options extends {name:string}, Info extends object>(definition: {
  implementation(ctx: RuleContext, options: Options): Info;
}): (options: Options) => Provider<Info> {
  return options => {
    let primary = false;
    const info = definition.implementation({
      declareFile: path => ({path}),
      actions: {
        run: action => {
          const name = action.name ?? options.name;
          if (name === options.name) primary = true;
          return genrule({...action, name});
        },
      },
    }, options);
    if (!primary) throw Error(`rule ${options.name} must declare its primary action`);
    return {...info, label: `:${options.name}` as Label};
  };
}

// Native tools own their incremental state. A declared output is snapshotted
// with its siblings, so a .NET assembly retains its runtime configuration.
type ToolCommand = Omit<Action, "out">;
function tool_build(options: ToolCommand & {out: string; executable?: boolean; launcher?: readonly [string, ...string[]]}): Artifact;
function tool_build(options: ToolCommand): void;
function tool_build(options: ToolCommand & {out?: string; executable?: boolean; launcher?: readonly [string, ...string[]]}): Artifact | void {
  const result = command("tool_build", options);
  if (options.out !== undefined) return result;
}
function command_run(options: ToolCommand): void { command("command_run", options); }

interface NativeOptions extends Target { flags?: readonly string[] }
function go_binary({pkg = ".", flags = [], ...target}: NativeOptions & {pkg?: string}) {
  return tool_build({...target, tool: "go", args: ["build", ...flags, "-o", "{out}", pkg],
    out: target.name, executable: true});
}
function go_test({pkg = "./...", flags = [], ...target}: NativeOptions & {pkg?: string}): void {
  command_test({...target, tool: "go", args: ["test", ...flags, pkg]});
}
function zig_binary({entry, flags = [], ...target}: NativeOptions & {entry: string}) {
  return tool_build({...target, tool: "zig", args: ["build-exe", entry, ...flags, "-femit-bin={out}"],
    out: target.name, executable: true});
}
function zig_test({entry, flags = [], ...target}: NativeOptions & {entry: string}): void {
  command_test({...target, tool: "zig", args: ["test", entry, ...flags]});
}
function dart_binary({entry, flags = [], ...target}: NativeOptions & {entry: string}) {
  return tool_build({...target, tool: "dart", args: ["compile", "exe", entry, ...flags, "-o", "{out}"],
    out: target.name, executable: true});
}
function dart_test({flags = [], ...target}: NativeOptions): void {
  command_test({...target, tool: "dart", args: ["test", ...flags]});
}
function java_binary({mainClass, flags = [], ...target}: NativeOptions & {mainClass:string; srcs:readonly string[]}) {
  return tool_build({...target, tool: "javac", args: ["-d", "{dir}", ...flags, ...target.srcs],
    out: mainClass.replaceAll(".", "/") + ".class", executable: true, launcher: ["java", "-cp", "{dir}", mainClass]});
}
interface DotnetOptions extends NativeOptions { project:string }
function dotnet_binary({project, assembly, flags = [], ...target}: DotnetOptions & {assembly?:string}) {
  const dll = assembly ?? project.split("/").pop()?.replace(/\.(cs|fs|vb)proj$/, "");
  if (!dll) throw Error("dotnet_binary needs an assembly name");
  return tool_build({...target, tool: "dotnet",
    args: ["build", project, "-c", "{configuration}", "-o", "{dir}", ...flags],
    out: dll + ".dll", executable: true, launcher: ["dotnet", "{out}"]});
}
function dotnet_test({project, flags = [], ...target}: DotnetOptions): void {
  command_test({...target, tool: "dotnet", args: ["test", project, "-c", "{configuration}", ...flags]});
}

type ScriptRuntime = "python3" | "node" | "bun" | "deno" | "dart" | "perl" | "tclsh" | "bash" | "java";
interface ScriptOptions extends Target {
  runtime: ScriptRuntime;
  entry: string;
  args?: readonly (string | Artifact)[];
  flags?: readonly string[];
}
function scriptCommand({runtime, entry, args = [], flags = [], ...target}: ScriptOptions) {
  const prefix = runtime === "deno" || runtime === "dart" ? ["run"] : [];
  return {...target, tool: runtime, args: [...prefix, ...flags, entry, ...args]};
}
function script_run(options: ScriptOptions): void { command_run(scriptCommand(options)); }
function script_test(options: ScriptOptions): void { command_test(scriptCommand(options)); }

type PackageManager = "npm" | "pnpm" | "bun" | "deno";
function package_script({manager, script, mode, ...target}: Target & {
  manager: PackageManager; script:string; mode:"build"|"run"|"test";
}): void {
  const options = {...target, tool: manager, args: [manager === "deno" ? "task" : "run", script]};
  if (mode === "test") command_test(options);
  else if (mode === "run") command_run({...options, args: [...options.args, ...(manager === "npm" ? ["--"] : [])]});
  else tool_build(options);
}
function proto_descriptor({flags = [], ...target}: NativeOptions & {srcs: readonly string[]}) {
  return tool_build({...target, tool: "protoc",
    args: ["--include_imports", "--descriptor_set_out={out}", ...flags, ...target.srcs], out: target.name + ".pb"});
}

// A workspace task identifies one script across all member packages.
// Keep references as objects until the entire build module has evaluated.
interface JsWorkspaceOptions {
  manager?: "npm" | "pnpm" | "bun" | "yarn";
  packages?: readonly string[];
  globalInputs?: readonly string[];
}

interface UpstreamTask { readonly upstreamOf: WorkspaceTask }
type WorkspaceDependency = WorkspaceTask | UpstreamTask | Dependency;
interface WorkspaceService {
  readonly name: string;
  dependsOn(...deps: WorkspaceDependency[]): this;
}
interface WorkspaceTask extends WorkspaceService {
  upstream(): UpstreamTask;
}

interface WorkspaceTaskOptions {
  deps?: readonly WorkspaceDependency[];
  topological?: boolean;
  inputs?: readonly string[];
  outputs?: readonly string[];
  env?: readonly string[];
  cache?: boolean;
}
interface JsWorkspace {
  task(name: string, options?: WorkspaceTaskOptions): WorkspaceTask;
  service(name: string, options?: Pick<WorkspaceTaskOptions, "deps">): WorkspaceService;
}

const __workspaces: Array<() => void> = [];
function __finishWorkspaces(): void {
  for (const emit of __workspaces) emit();
}

function js_workspace(options: JsWorkspaceOptions = {}): JsWorkspace {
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
    const {deps = [], topological, ...rest} = config;
    const dependsOn = deps.map(resolve);
    if (topological) dependsOn.push("^" + name);
    tasks.set(name, {...rest, dependsOn, persistent});
    return {
      name,
      dependsOn<T>(this: T, ...extra: WorkspaceDependency[]): T {
        dependsOn.push(...extra.map(resolve));
        return this;
      },
    };
  }

  __workspaces.push(() => __emit({
    ...options, kind: "js_workspace", name: "__js", tasks: Object.fromEntries(tasks),
  }));
  return {
    task(name, config = {}) {
      const task: WorkspaceTask = {
        ...declare(name, config, false),
        upstream() { return upstream; },
      };
      const upstream: UpstreamTask = {upstreamOf: task};
      refs.set(task, name);
      refs.set(upstream, "^" + name);
      return task;
    },
    service(name, config = {}) { return declare(name, config, true); },
  };
}
