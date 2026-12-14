// Versions refer to upstream executables. Rule snapshots are pinned by the CLI.
export type PythonStandalone = { readonly kind: "bazel"; readonly rule: "rules_python" };
export type Yq = { readonly kind: "bazel"; readonly rule: "bazel-lib/yq" };

export const bazel = {
  pythonStandalone: (): PythonStandalone => ({ kind: "bazel", rule: "rules_python" }),
  yq: (): Yq => ({ kind: "bazel", rule: "bazel-lib/yq" }),
};
