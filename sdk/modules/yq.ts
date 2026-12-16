import { emit } from "anvix/internal";
import { bazel, type Yq } from "./providers/bazel.ts";
import type { Mise } from "./mise.ts";
import type { ArchiveProvider } from "./providers/archive.ts";
import type { System } from "./system.ts";
import type { Version, Exact } from "./toolchain.ts";

export interface YqToolchainOptions {
  readonly version: Version;
  readonly provider?: Yq | Mise | System | ArchiveProvider;
}

export const yq = {
  toolchain<const T extends YqToolchainOptions>(options: Exact<YqToolchainOptions, T>) {
    const { version, provider = bazel.yq() } = options;
    emit({ kind: "toolchain", name: "yq", version, provider });
  },
};
