import type { NativeInputs } from "./native.ts";
import { emitTarget, type Target } from "anvix/core";
import type { ZigToolchain } from "./zig.ts";
import type { Exact } from "./toolchain.ts";

export interface CargoOptions {
  /** Expose pinned sources under .anvix/external/by-name/<name> for Cargo path dependencies. */
  externalSources?: readonly string[];
  env?: Readonly<Record<string, string>>;
  manifest?: string;
  package?: string;
  locked?: boolean;
  features?: readonly string[];
  allFeatures?: boolean;
  noDefaultFeatures?: boolean;
  profile?: string;
  target?: string;
}
export type CargoBuildOptions = Omit<CargoOptions, "target"> & {
  glibc?: never;
  native?: NativeInputs;
} & (
    | { toolchain: ZigToolchain; target?: never; builder?: never }
    | { toolchain?: never; target?: string; builder?: ReturnType<typeof zigbuild> }
  );
export type CargoBinary = Target &
  CargoBuildOptions & {
    bin?: string;
    /** Opt in only when Cargo dep-info, declared deps and env cover all build-script inputs. */
    freshness?: "cargo" | "depInfo";
  };

function cargoWorkspace(
  options: Omit<CargoOptions, "package"> &
    Pick<Target, "visibility"> & { native?: NativeInputs } = {},
): void {
  emitTarget("cargo_workspace", { ...options, name: "__cargo" });
}
function buildOptions(options: Target & CargoBuildOptions) {
  const { toolchain, ...rest } = options;
  if (!toolchain) return rest;
  if (toolchain.kind !== "zig" || rest.target !== undefined || rest.builder !== undefined)
    throw Error("conflicting Cargo toolchain");
  return { ...rest, target: toolchain.target, builder: zigbuild({ glibc: toolchain.glibc }) };
}
function cargoLibrary(options: Target & CargoBuildOptions) {
  return emitTarget("cargo_library", buildOptions(options));
}
function cargoTest(
  options: Target & CargoOptions & { test?: string; native?: NativeInputs },
): void {
  emitTarget("cargo_test", options);
}
function cargoBinary(options: CargoBinary) {
  return emitTarget("cargo_binary", buildOptions(options));
}

export type ZigbuildOptions = { readonly glibc?: `2.${bigint}` };

export function zigbuild<const T extends ZigbuildOptions>(options?: Exact<ZigbuildOptions, T>) {
  return { ...options, kind: "zigbuild" } as const;
}

export const workspace = cargoWorkspace;
export const binary = cargoBinary;
export const library = cargoLibrary;
export const test = cargoTest;
