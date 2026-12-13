// Evaluated as a global script before BUILD.ts. Only these two primitives
// cross the QuickJS boundary. Rules describe work and cannot execute tools.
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
function genrule(options: Action) { return command("genrule", options); }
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
