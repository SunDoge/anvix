import { capture } from "anvix/internal";
import { finishWorkspaces } from "anvix/workspace";

export interface Declaration {
  readonly name: string;
  readonly kind: string;
  readonly deps?: readonly string[];
  readonly srcs?: readonly string[];
  readonly out?: string;
  readonly [key: string]: unknown;
}

/** Inspect the declarations emitted by a synchronous rule, without executing tools. */
export function analyze(options: (() => unknown) | { target?: string; build: () => unknown }) {
  const { target, build } =
    typeof options === "function" ? { target: undefined, build: options } : options;
  const items = capture(target, () => {
    const result = build();
    finishWorkspaces();
    return result;
  });
  const targets = items.map((item) => {
    if (!(
      "name" in item &&
      typeof item.name === "string" &&
      "kind" in item &&
      typeof item.kind === "string"
    ))
      throw Error("analyze expects target declarations");
    return item as Declaration;
  });
  return { targets, outputs: targets.flatMap((t) => (typeof t.out === "string" ? [t.out] : [])) };
}
