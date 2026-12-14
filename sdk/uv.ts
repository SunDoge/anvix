interface UvProject {
  project?: string;
  package?: string;
}
interface UvEnvironment extends UvProject {
  locked?: boolean;
  extras?: readonly string[];
  groups?: readonly string[];
}
function uv_workspace(options: Omit<UvEnvironment, "package"> = {}): void {
  emitTarget("uv_workspace", { ...options, name: "__uv" });
}
function uv_wheel(options: Target & UvProject) {
  return emitTarget("uv_wheel", options);
}
function uv_sync(options: Target & UvEnvironment): void {
  emitTarget("uv_sync", options);
}
function uv_run(options: Target & UvEnvironment & { args: readonly [string, ...string[]] }): void {
  emitTarget("uv_run", options);
}
function uv_test(options: Target & UvEnvironment & { args?: readonly string[] }): void {
  emitTarget("uv_test", options);
}
