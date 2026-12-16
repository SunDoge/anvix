import type { NativeInputs } from "./native.ts";
import {
  TargetTag,
  batchTarget,
  batchCommand,
  canBatchCommand,
  emit,
  globFiles,
} from "anvix/internal";
import { config } from "anvix/platform";

export type Label = `:${string}` | `//${string}:${string}`;
export interface Artifact {
  readonly label: Label;
}
/** Binary artifact usable directly as a command or a cached generator. */
export interface Executable extends Artifact {
  run(options: Omit<ToolCommand, "tool">): void;
  generate(options: Omit<GenRuleOptions, "tool">): Artifact;
}

function executable(binary: Artifact): Executable {
  return {
    ...binary,
    run(action) {
      commandRun({ ...action, tool: binary });
    },
    generate(action) {
      return genRule({ ...action, tool: binary });
    },
  };
}

export type Dependency = Label | Artifact;
export type Provider<T extends object> = Artifact & Readonly<T>;

export type Visibility =
  | "//visibility:public"
  | "//visibility:private"
  | `//${string}:__pkg__`
  | `//${string}:__subpackages__`;
export type Source = string | Artifact;
export interface Target {
  visibility?: readonly Visibility[];
  name: string;
  srcs?: readonly Source[];
  deps?: readonly Dependency[];
}

export interface OutputFile {
  readonly path: string;
}
/** A successful, output-free build step. Cannot be passed as a file. */
export interface BuildStep {
  readonly step: Label;
}
export type Prerequisite = Label | BuildStep;
export function prerequisite(dep: Prerequisite) {
  return reference(typeof dep === "string" ? dep : dep.step);
}
export interface Action extends Target {
  after?: readonly Prerequisite[];
  native?: NativeInputs;
  tool: string | Artifact;
  args: readonly (string | Artifact | OutputFile)[];
  out: string | OutputFile;
  env?: Readonly<Record<string, string>>;
}

export function glob(include: readonly string[], exclude: readonly string[] = []): string[] {
  return globFiles(include, exclude);
}

const defaults = new WeakMap<object, readonly Visibility[]>();
export function packageDefaults(options: { visibility: readonly Visibility[] }) {
  if (defaults.has(config)) throw Error("duplicate packageDefaults");
  defaults.set(config, Object.freeze([...options.visibility]));
}
export function defaultVisibility() {
  return defaults.get(config);
}
export function reference(source: Source): string {
  const label = typeof source === "string" ? source : source.label;
  // An absolute label inside an imported BUILD.ts belongs to that source.
  if (
    !label.startsWith("//") ||
    !config.package.startsWith(".anvix/external/by-name/") ||
    label.startsWith("//.anvix/") ||
    label.startsWith("//visibility:")
  )
    return label;
  const root = config.package.split("/").slice(0, 4).join("/");
  return "//" + root + (label.startsWith("//:") ? "" : "/") + label.slice(2);
}

function canPackTarget(options: Pick<Target, "name" | "visibility">, field: "srcs" | "actual") {
  if (
    typeof options.name !== "string" ||
    options.visibility !== undefined ||
    defaultVisibility() !== undefined
  )
    return false;
  const keys = Object.keys(options);
  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    if (key !== "name" && key !== field && key !== "visibility") return false;
  }
  return true;
}

export function fileGroup(options: Omit<Target, "deps"> & { srcs: readonly Source[] }): Artifact {
  if (
    canPackTarget(options, "srcs") &&
    Array.isArray(options.srcs) &&
    canBatchCommand(options.srcs.length, true)
  ) {
    const handle = batchTarget(
      TargetTag.Filegroup,
      options.name,
      options.srcs.map(packedReference),
    );
    if (handle !== undefined) return artifactFor(options.name, handle);
  }
  return emitTarget("filegroup", options);
}

export function alias(
  options: Pick<Target, "name" | "visibility"> & { actual: Dependency },
): Artifact {
  if (canPackTarget(options, "actual") && canBatchCommand(1, true)) {
    const handle = batchTarget(TargetTag.Alias, options.name, [packedReference(options.actual)]);
    if (handle !== undefined) return artifactFor(options.name, handle);
  }
  const { actual, ...target } = options;
  return emitTarget("alias", { ...target, deps: [actual] });
}

type TargetDeclaration = Target & { hdrs?: readonly Source[] };
export function emitTarget(
  kind: "cargo_binary" | "cc_binary",
  target: TargetDeclaration,
): Executable;
export function emitTarget(kind: string, target: TargetDeclaration): Artifact;
export function emitTarget(kind: string, target: TargetDeclaration): Artifact {
  const deps = (target.deps ?? []).map(reference);
  emit({
    ...target,
    kind,
    deps,
    visibility: (target.visibility ?? defaultVisibility())?.map(reference),
    srcs: target.srcs?.map(reference),
    hdrs: target.hdrs?.map(reference),
  });
  const artifact: Artifact = { label: `:${target.name}` };
  return kind === "cargo_binary" || kind === "cc_binary" ? executable(artifact) : artifact;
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
    after: options.after?.map(prerequisite),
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

// Native handles are evaluation-local. Copies and foreign providers still
// resolve through their public label. No handle is exposed on the artifact.
const handles = new WeakMap<Artifact, number>();
let scratch: { args: string[]; refs: (string | number)[] } | undefined;

function packedReference(value: Source): string | number {
  if (typeof value === "string") return value.startsWith("//") ? reference(value) : value;
  return handles.get(value) ?? reference(value);
}

function appendArgument(items: (string | number)[], start: number, artifact: Artifact): string {
  const index = items.length - start;
  items.push(packedReference(artifact));
  return `{dep:${index}}`;
}

function pack({ name, tool, out, args, srcs, deps }: Action): Artifact | undefined {
  const path = typeof out === "string" ? out : out?.path;
  if (typeof path !== "string") return;
  // Snapshot getters before writing the shared buffer. A getter may itself
  // emit a command, so only return the scratch arrays after submission.
  const batch = scratch ?? { args: [], refs: [] };
  scratch = undefined;
  const refs = batch.refs;
  const sources = srcs?.length ?? 0;
  if (srcs) for (let i = 0; i < sources; i++) refs.push(packedReference(srcs[i]!));
  if (deps) for (let i = 0; i < deps.length; i++) refs.push(packedReference(deps[i]!));
  // Explicit deps precede implicit tool and argument deps, just as in command().
  const executable = typeof tool === "string" ? tool : appendArgument(refs, sources, tool);
  for (let i = 0; i < args.length; i++) {
    const arg = args[i]!;
    if (typeof arg === "string") batch.args[i] = arg;
    else if ("label" in arg) batch.args[i] = appendArgument(refs, sources, arg);
    else if (arg === out) batch.args[i] = "{out}";
    else throw Error("output must be declared by this action");
  }
  const handle = batchCommand(name, executable, path, batch.args, sources, refs);
  batch.args.length = 0;
  refs.length = 0;
  scratch = batch;
  if (handle === undefined) return;
  return artifactFor(name, handle);
}

function artifactFor(name: string, handle: number): Artifact {
  const artifact: Artifact = { label: `:${name}` };
  handles.set(artifact, handle);
  return artifact;
}

function simpleCommand(options: Action): boolean {
  // Object spread in the generic path only forwards own enumerable keys.
  const keys = Object.keys(options);
  for (let i = 0; i < keys.length; i++) {
    const key = keys[i];
    if (
      key !== "name" &&
      key !== "tool" &&
      key !== "out" &&
      key !== "args" &&
      key !== "srcs" &&
      key !== "deps"
    )
      return false;
  }
  return (
    typeof options.name === "string" &&
    Array.isArray(options.args) &&
    canBatchCommand(options.args.length + (options.srcs?.length ?? 0) + (options.deps?.length ?? 0))
  );
}

export interface GenRuleOptions extends Action {
  publish?: readonly string[];
  /** Export the single out file and a SHA-256 checksum with anvix package. */
  package?: boolean;
}

export function genRule(options: GenRuleOptions): Artifact {
  // Extra fields and visibility require the full provider representation.
  if (defaultVisibility() === undefined && simpleCommand(options)) {
    const artifact = pack(options);
    if (artifact) return artifact;
  }
  return command("genrule", options);
}
export function commandTest(options: Omit<Action, "out"> & { manual?: boolean }) {
  return command("command_test", options);
}

export interface RuleContext {
  declareFile(path: string): OutputFile;
  actions: { run(action: Omit<Action, "name"> & { name?: string }): Artifact };
}

// Intermediate actions get distinct labels. The primary action uses the
// caller's target name, which can then be referenced across package boundaries.
export function rule<
  Options extends Pick<Target, "name" | "visibility">,
  Info extends object,
>(definition: {
  implementation(ctx: RuleContext, options: Options): Info;
}): (options: Options & Pick<Target, "visibility">) => Provider<Info> {
  return (options) => {
    let primary: Artifact | undefined;
    const info = definition.implementation(
      {
        declareFile: (path) => ({ path }),
        actions: {
          run: (action) => {
            const name = action.name ?? options.name;
            const artifact =
              name === options.name && options.visibility
                ? genRule({ ...action, name, visibility: options.visibility })
                : genRule({ ...action, name });
            if (name === options.name) primary = artifact;
            return artifact;
          },
        },
      },
      options,
    );
    if (!primary) throw Error(`rule ${options.name} must declare its primary action`);
    const provider = { ...info, label: `:${options.name}` as Label };
    const handle = handles.get(primary);
    if (handle !== undefined) handles.set(provider, handle);
    return provider;
  };
}

// Native tools own their incremental state. A declared output is snapshotted
// with its siblings, so a .NET assembly retains its runtime configuration.
export type ToolCommand = Omit<Action, "out">;
type ToolOutput = ToolCommand & {
  package?: boolean;
  out: string;
  executable?: boolean;
  launcher?: readonly [string, ...string[]];
};
export function toolBuild(options: ToolOutput & { executable: true }): Executable;
export function toolBuild(options: ToolOutput): Artifact;
export function toolBuild(options: ToolCommand): BuildStep;
export function toolBuild(options: ToolOutput | ToolCommand): Artifact | BuildStep {
  const result = command("tool_build", options);
  if ("out" in options) return options.executable ? executable(result) : result;
  return { step: result.label };
}
export function commandRun(options: ToolCommand): void {
  command("command_run", options);
}
