import { mise, type Mise } from "./mise.ts";
import type { ArchiveProvider } from "./providers/archive.ts";
import type { System } from "./system.ts";
import type { Exact, Version } from "./toolchain.ts";

export type LisetteToolchainOptions = {
  readonly version: Version;
  readonly provider?: Mise | System | ArchiveProvider;
};

export const binary = lisetteBinary;
export const library = lisetteLibrary;
export const check = lisetteCheck;
export const test = lisetteTest;

export const lisette = {
  toolchain<const T extends LisetteToolchainOptions>(options: Exact<LisetteToolchainOptions, T>) {
    const { version, provider = mise() } = options;
    __emit({
      kind: "toolchain",
      name: "lis",
      version,
      provider: provider.kind === "mise" ? { package: "lisette", ...provider } : provider,
    });
  },
  binary,
  library,
  check,
  test,
};
