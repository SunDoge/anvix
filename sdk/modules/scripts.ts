import { commandTest, commandRun, type Artifact, type Target } from "anvix/core";

export type ScriptRuntime =
  | "python3"
  | "node"
  | "bun"
  | "deno"
  | "dart"
  | "perl"
  | "tclsh"
  | "bash"
  | "java";
export interface ScriptOptions extends Target {
  runtime: ScriptRuntime;
  entry: string;
  args?: readonly (string | Artifact)[];
  flags?: readonly string[];
}
function scriptCommand({ runtime, entry, args = [], flags = [], ...target }: ScriptOptions) {
  const prefix = runtime === "deno" || runtime === "dart" ? ["run"] : [];
  return { ...target, tool: runtime, args: [...prefix, ...flags, entry, ...args] };
}
export function scriptRun(options: ScriptOptions): void {
  commandRun(scriptCommand(options));
}
export function scriptTest(options: ScriptOptions): void {
  commandTest(scriptCommand(options));
}
