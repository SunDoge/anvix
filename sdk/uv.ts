interface UvProject {
  project?: string;
  package?: string;
}
interface UvEnvironment extends UvProject {
  locked?: boolean;
  extras?: readonly string[];
  groups?: readonly string[];
}
function uvWorkspace(
  options: Omit<UvEnvironment, "package"> & Pick<Target, "visibility"> = {},
): void {
  emitTarget("uv_workspace", { ...options, name: "__uv" });
}
function uvWheel(options: Target & UvProject) {
  return emitTarget("uv_wheel", options);
}
function uvSync(options: Target & UvEnvironment): void {
  emitTarget("uv_sync", options);
}
function uvRun(options: Target & UvEnvironment & { args: readonly [string, ...string[]] }): void {
  emitTarget("uv_run", options);
}
function uvTest(options: Target & UvEnvironment & { args?: readonly string[] }): void {
  emitTarget("uv_test", options);
}
