import { emit } from "anvix/internal";
import { createWorkspace, type JsWorkspace } from "anvix/workspace";
import { mise, type Mise } from "./mise.ts";
import type { ArchiveProvider } from "./providers/archive.ts";
import type { System } from "./system.ts";
import type { Version, Exact, ToolchainOptions } from "./toolchain.ts";

export type BunToolchainOptions =
  | { readonly version: Version | "canary"; readonly provider?: Mise }
  | ToolchainOptions<Version, System | ArchiveProvider>;

export const bun = {
  toolchain<const T extends BunToolchainOptions>(options: Exact<BunToolchainOptions, T>) {
    const { version, provider = mise() } = options;
    emit({ kind: "toolchain", name: "bun", version, provider });
  },
  project(): JsWorkspace {
    return createWorkspace({ manager: "bun" }, true);
  },
};
