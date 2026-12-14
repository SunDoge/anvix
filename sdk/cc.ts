interface CcTarget extends Target {
  clang?: boolean;
  srcs: readonly string[];
  hdrs?: readonly string[];
  includes?: readonly string[];
  publicIncludes?: readonly string[];
  flags?: readonly string[];
  linkFlags?: readonly string[];
  standard?: string;
}

function cc_binary(options: CcTarget) {
  return emitTarget("cc_binary", options);
}
function cc_library(options: CcTarget) {
  return emitTarget("cc_library", options);
}
function cc_shared(options: CcTarget) {
  return emitTarget("cc_shared", options);
}
function cc_test(options: CcTarget) {
  return emitTarget("cc_test", options);
}
