import { emit } from "anvix/internal";
import { mise, type Mise } from "./mise.ts";
import type { ArchiveProvider } from "./providers/archive.ts";
import type { System } from "./system.ts";
import type { Version, Exact, ToolchainOptions } from "./toolchain.ts";
import type { PythonStandalone } from "./providers/bazel.ts";

export type PythonToolchainOptions =
  | { readonly version: Version; readonly provider?: Mise }
  | ToolchainOptions<Version, System | ArchiveProvider | PythonStandalone>;

export const python = {
  toolchain<const T extends PythonToolchainOptions>(options: Exact<PythonToolchainOptions, T>) {
    const { version, provider = mise() } = options;
    emit({ kind: "toolchain", name: "python", version, provider });
  },
};
