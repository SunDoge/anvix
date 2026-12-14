interface CargoOptions {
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
interface CargoBinary extends Target, CargoOptions {
  bin?: string;
}

function cargo_workspace(options: Omit<CargoOptions, "package"> = {}): void {
  emitTarget("cargo_workspace", { ...options, name: "__cargo" });
}
function cargo_library(options: Target & CargoOptions) {
  return emitTarget("cargo_library", options);
}
function cargo_test(options: Target & CargoOptions & { test?: string }): void {
  emitTarget("cargo_test", options);
}
function cargo_binary(options: CargoBinary) {
  return emitTarget("cargo_binary", options);
}
