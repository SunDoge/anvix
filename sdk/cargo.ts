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
  /** Opt in only when Cargo dep-info, declared deps and env cover all build-script inputs. */
  freshness?: "cargo" | "depInfo";
}

function cargoWorkspace(
  options: Omit<CargoOptions, "package"> & Pick<Target, "visibility"> = {},
): void {
  emitTarget("cargo_workspace", { ...options, name: "__cargo" });
}
function cargoLibrary(options: Target & CargoOptions) {
  return emitTarget("cargo_library", options);
}
function cargoTest(options: Target & CargoOptions & { test?: string }): void {
  emitTarget("cargo_test", options);
}
function cargoBinary(options: CargoBinary) {
  return emitTarget("cargo_binary", options);
}
