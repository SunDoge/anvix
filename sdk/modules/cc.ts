import type { NativeInputs } from "./native.ts";
import { emitTarget, type Target, type Source } from "anvix/core";

import type { ZigToolchain } from "./zig.ts";
export type CcTarget = Target &
  ({ toolchain: ZigToolchain; clang?: never } | { toolchain?: never; clang?: boolean }) & {
    native?: NativeInputs;
    srcs: readonly Source[];
    hdrs?: readonly Source[];
    includes?: readonly string[];
    publicIncludes?: readonly string[];
    flags?: readonly string[];
    linkFlags?: readonly string[];
    standard?: string;
  };

function ccOptions(options: CcTarget) {
  const { toolchain, ...rest } = options;
  if (!toolchain) return rest;
  if (toolchain.kind !== "zig" || rest.clang !== undefined)
    throw Error("conflicting C/C++ toolchain");
  return { ...rest, zig: { target: toolchain.target, glibc: toolchain.glibc } };
}
function ccBinary(options: CcTarget) {
  return emitTarget("cc_binary", ccOptions(options));
}
function ccLibrary(options: CcTarget) {
  return emitTarget("cc_library", ccOptions(options));
}
function ccShared(options: CcTarget) {
  return emitTarget("cc_shared", ccOptions(options));
}
function ccTest(options: CcTarget) {
  return emitTarget("cc_test", ccOptions(options));
}

export const binary = ccBinary;
export const library = ccLibrary;
export const test = ccTest;
export const shared = ccShared;
