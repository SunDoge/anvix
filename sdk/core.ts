// Evaluated as a global script before BUILD.ts. Only these primitives
// cross the QuickJS boundary. Rules describe work and cannot execute tools.
declare const __target: string | undefined;
declare const __host: { readonly os: string; readonly arch: string };
declare function __emit(value: object): void;
declare function __glob(include: readonly string[], exclude: readonly string[]): string[];
declare function __externalGlob(
  name: string,
  include: readonly string[],
  exclude: readonly string[],
): string[];

type Label = `:${string}` | `//${string}:${string}`;
interface Artifact {
  readonly label: Label;
}
type Dependency = Label | Artifact;
type Provider<T extends object> = Artifact & Readonly<T>;

type Visibility =
  | "//visibility:public"
  | "//visibility:private"
  | `//${string}:__pkg__`
  | `//${string}:__subpackages__`;
type Source = string | Artifact;
interface Target {
  visibility?: readonly Visibility[];
  name: string;
  srcs?: readonly Source[];
  deps?: readonly Dependency[];
}

interface OutputFile {
  readonly path: string;
}
interface Action extends Target {
  tool: string | Artifact;
  args: readonly (string | Artifact | OutputFile)[];
  out: string | OutputFile;
  env?: Readonly<Record<string, string>>;
}

function glob(include: readonly string[], exclude: readonly string[] = []): string[] {
  return __glob(include, exclude);
}

function __reference(source: Source): string {
  const label = typeof source === "string" ? source : source.label;
  // An absolute label inside an imported BUILD.ts belongs to that source.
  if (
    !label.startsWith("//") ||
    !__package.startsWith(".anvix/external/by-name/") ||
    label.startsWith("//.anvix/") ||
    label.startsWith("//visibility:")
  )
    return label;
  const root = __package.split("/").slice(0, 4).join("/");
  return "//" + root + (label.startsWith("//:") ? "" : "/") + label.slice(2);
}

let __visibility: readonly Visibility[] | undefined;
function packageDefaults(options: { visibility: readonly Visibility[] }): void {
  if (__visibility !== undefined) throw Error("duplicate packageDefaults");
  __visibility = options.visibility;
}

function fileGroup(options: Omit<Target, "deps"> & { srcs: readonly Source[] }): Artifact {
  return emitTarget("filegroup", options);
}

function alias({
  actual,
  ...target
}: Pick<Target, "name" | "visibility"> & { actual: Dependency }): Artifact {
  return emitTarget("alias", { ...target, deps: [actual] });
}

function emitTarget(kind: string, target: Target & { hdrs?: readonly Source[] }): Artifact {
  const deps = (target.deps ?? []).map(__reference);
  __emit({
    ...target,
    kind,
    deps,
    visibility: (target.visibility ?? __visibility)?.map(__reference),
    srcs: target.srcs?.map(__reference),
    hdrs: target.hdrs?.map(__reference),
  });
  return { label: `:${target.name}` };
}

function command(kind: string, options: Omit<Action, "out"> & { out?: string | OutputFile }) {
  const { tool, args, out, ...rest } = options;
  const deps = [...(options.deps ?? [])];
  const reference = (artifact: Artifact) => {
    deps.push(artifact);
    return `{dep:${deps.length - 1}}`;
  };
  const lowered = {
    ...rest,
    tool: typeof tool === "string" ? tool : reference(tool),
    args: args.map((arg) => {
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
function genRule(options: Action & { publish?: readonly string[] }) {
  return command("genrule", options);
}
function commandTest(options: Omit<Action, "out"> & { manual?: boolean }) {
  return command("command_test", options);
}

interface RuleContext {
  declareFile(path: string): OutputFile;
  actions: { run(action: Omit<Action, "name"> & { name?: string }): Artifact };
}

// Intermediate actions get distinct labels. The primary action uses the
// caller's target name, which can then be referenced across package boundaries.
function rule<
  Options extends Pick<Target, "name" | "visibility">,
  Info extends object,
>(definition: {
  implementation(ctx: RuleContext, options: Options): Info;
}): (options: Options & Pick<Target, "visibility">) => Provider<Info> {
  return (options) => {
    let primary = false;
    const info = definition.implementation(
      {
        declareFile: (path) => ({ path }),
        actions: {
          run: (action) => {
            const name = action.name ?? options.name;
            if (name === options.name) primary = true;
            if (name === options.name && options.visibility) {
              return genRule({ ...action, name, visibility: options.visibility });
            }
            return genRule({ ...action, name });
          },
        },
      },
      options,
    );
    if (!primary) throw Error(`rule ${options.name} must declare its primary action`);
    return { ...info, label: `:${options.name}` as Label };
  };
}

// Native tools own their incremental state. A declared output is snapshotted
// with its siblings, so a .NET assembly retains its runtime configuration.
type ToolCommand = Omit<Action, "out">;
function toolBuild(
  options: ToolCommand & {
    out: string;
    executable?: boolean;
    launcher?: readonly [string, ...string[]];
  },
): Artifact;
function toolBuild(options: ToolCommand): void;
function toolBuild(
  options: ToolCommand & {
    out?: string;
    executable?: boolean;
    launcher?: readonly [string, ...string[]];
  },
): Artifact | void {
  const result = command("tool_build", options);
  if (options.out !== undefined) return result;
}
function commandRun(options: ToolCommand): void {
  command("command_run", options);
}
