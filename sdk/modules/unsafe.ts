import { commandRun, commandTest, genRule, toolBuild } from "./core.ts";
import type { Artifact, BuildStep, ToolCommand } from "./core.ts";

export type BashOptions = Omit<ToolCommand, "tool" | "args" | "native"> & {
  args?: readonly (string | Artifact)[];
} & ({ script: string; file?: never } | { file: string; script?: never });

type Output = { out: string; package?: boolean };

/** Declare host commands synchronously. The commands run only when their targets execute. */
export function unsafe<T>(
  declare: (tools: { readonly bash: ReturnType<typeof createBash> }) => T,
): T {
  let active = true;
  try {
    return declare({ bash: createBash(() => active) });
  } finally {
    active = false;
  }
}

function createBash(active: () => boolean) {
  function command(options: BashOptions, output = false) {
    if (!active()) throw Error("Bash rules must be declared inside unsafe()");
    if ((options.script === undefined) === (options.file === undefined))
      throw Error("Bash requires exactly one of script or file");
    const { script, file, args = [], ...rest } = options;
    const target = { ...rest, unsafeBash: { file } };
    const flags = ["-euo", "pipefail"];
    if (file !== undefined) {
      if (!file || file === "-") throw Error("expected a Bash script file");
      target.srcs = [...(target.srcs ?? []), file];
      if (!output)
        return { ...target, tool: "bash", args: [...flags, "--", "{literal}" + file, ...args] };
    }
    const body =
      (output ? 'export ANVIX_OUT="$1"\nshift\n' : "") +
      (script ?? 'exec "$BASH" -euo pipefail -- "$@"');
    return {
      ...target,
      tool: "bash",
      args: [
        ...flags,
        "-c",
        "--",
        "{literal}" + body,
        "{literal}" + target.name,
        ...(output ? ["{out}"] : []),
        ...(file !== undefined ? ["{literal}" + file] : []),
        ...args,
      ],
    };
  }

  function run(options: BashOptions): void {
    commandRun(command(options));
  }

  function test(options: BashOptions & { manual?: boolean }): void {
    commandTest(command(options));
  }

  function build(options: BashOptions & Output): Artifact;
  function build(options: BashOptions & { out?: never; package?: never }): BuildStep;
  function build(options: BashOptions & Partial<Output>): Artifact | BuildStep {
    if (options.out === undefined) return toolBuild(command(options));
    return toolBuild({ ...command(options, true), out: options.out });
  }

  /** Cache only scripts whose complete inputs are declared. */
  function generate(options: BashOptions & Output): Artifact {
    return genRule({ ...command(options, true), out: options.out });
  }

  return { run, test, build, generate };
}
