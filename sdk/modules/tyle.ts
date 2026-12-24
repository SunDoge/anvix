import { genRule, type Artifact, type Source, type Target } from "anvix/core";

/** One action per entry file. Include imported files and lockfiles in srcs. */
export type Bundle = Target & { source: Source } & (
    | {
        tool?: string | Artifact;
        entries?: readonly string[];
        treeShake?: boolean;
        out?: string;
        compiler?: never;
      }
    | {
        /** Host compiler invoked as <compiler> <entry file> <output file>. */
        compiler: Artifact;
        out: string;
        tool?: never;
        entries?: never;
        treeShake?: never;
      }
  );

export function bundle(options: Bundle): Artifact {
  const { source, entries = [], treeShake, tool, compiler, out, srcs = [], ...target } = options;
  return genRule({
    ...target,
    srcs: [source, ...srcs],
    tool: compiler ?? tool ?? "tyle",
    args: compiler
      ? ["{src:0}", "{out}"]
      : [
          "bundle",
          ...(treeShake ? ["--tree-shake"] : []),
          ...entries.flatMap((entry) => ["--entry", entry]),
          "-o",
          "{out}",
          "{src:0}",
        ],
    out: out ?? target.name + ".tylb",
  });
}
