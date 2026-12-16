import { emit } from "anvix/internal";
import type { Mise } from "./mise.ts";
import type { System } from "./system.ts";
import type { ArchiveProvider } from "./providers/archive.ts";

export type Version = `${number}.${number}.${number}`;
export type ToolchainOptions<V extends string, P> = {
  readonly version: V;
  readonly provider: P;
};

// Check extra keys even when the caller passes a variable.
export type Exact<Shape, Input extends Shape> = Input &
  Record<Exclude<keyof Input, keyof Shape>, never>;

// Custom executables can be registered directly by their provider. Built-in
// tools use their language module so release constraints cannot be bypassed.
type Builtin = "rust" | "rustc" | "cargo" | "python" | "python3" | "bun" | "go" | "lis" | "yq";
export function namedProvider<const P extends Mise | System | ArchiveProvider>(provider: P) {
  return {
    ...provider,
    toolchain<const N extends string>({
      name,
      version,
    }: {
      name: N extends Builtin ? never : N;
      version: string;
    }) {
      emit({ kind: "toolchain", name, version, provider });
    },
  };
}
