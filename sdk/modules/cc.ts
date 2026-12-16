import { emitTarget, type Target, type Source } from "anvix/core";

export interface CcTarget extends Target {
  clang?: boolean;
  srcs: readonly Source[];
  hdrs?: readonly Source[];
  includes?: readonly string[];
  publicIncludes?: readonly string[];
  flags?: readonly string[];
  linkFlags?: readonly string[];
  standard?: string;
}

function ccBinary(options: CcTarget) {
  return emitTarget("cc_binary", options);
}
function ccLibrary(options: CcTarget) {
  return emitTarget("cc_library", options);
}
function ccShared(options: CcTarget) {
  return emitTarget("cc_shared", options);
}
function ccTest(options: CcTarget) {
  return emitTarget("cc_test", options);
}

export const binary = ccBinary;
export const library = ccLibrary;
export const test = ccTest;
export const shared = ccShared;
