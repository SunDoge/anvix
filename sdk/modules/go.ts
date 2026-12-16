import { emit } from "anvix/internal";
import { goBinary, goTest } from "anvix/tools";
import { mise, type Mise } from "./mise.ts";
import type { ArchiveProvider } from "./providers/archive.ts";
import type { System } from "./system.ts";
import type { Version, Exact, ToolchainOptions } from "./toolchain.ts";

export type GoToolchainOptions =
  | { readonly version: Version | `${number}.${number}`; readonly provider?: Mise }
  | ToolchainOptions<Version, System | ArchiveProvider>;

export const binary = goBinary;
export const test = goTest;

export const go = {
  toolchain<const T extends GoToolchainOptions>(options: Exact<GoToolchainOptions, T>) {
    const { version, provider = mise() } = options;
    emit({ kind: "toolchain", name: "go", version, provider });
  },
  binary,
  test,
};
