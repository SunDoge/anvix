import { emit } from "anvix/internal";
import {
  binary as cargoBinary,
  workspace as cargoWorkspace,
  test as cargoTest,
  library as cargoLibrary,
} from "anvix/cargo";
import { rustup, type Rustup, type RustupRelease } from "./rustup.ts";
import type { Exact, ToolchainOptions, Version } from "./toolchain.ts";
import type { System } from "./system.ts";

export type RustToolchainOptions =
  | (ToolchainOptions<Version, System> & { channel?: never; date?: never })
  | (RustupRelease & { readonly provider?: Rustup });

export const rust = {
  toolchain<const T extends RustToolchainOptions>(options: Exact<RustToolchainOptions, T>) {
    const { channel, version, date, provider = rustup() } = options;
    const release = version ?? (date ? `${channel}-${date}` : channel);
    emit({ kind: "toolchain", name: "rust", version: release, provider });
  },
  binary: cargoBinary,
  library: cargoLibrary,
  test: cargoTest,
  workspace: cargoWorkspace,
};
