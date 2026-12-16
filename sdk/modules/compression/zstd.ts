import type { ZstdLevel } from "anvix/workspace";
import type { Exact } from "../toolchain.ts";

export interface ZstdOptions {
  readonly level?: ZstdLevel;
}

export function zstd<const T extends ZstdOptions>(options?: Exact<ZstdOptions, T>) {
  return { kind: "zstd", level: options?.level ?? 3 } as const;
}
