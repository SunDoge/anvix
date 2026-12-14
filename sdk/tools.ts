interface NativeOptions extends Target {
  flags?: readonly string[];
}
function go_binary({ pkg = ".", flags = [], ...target }: NativeOptions & { pkg?: string }) {
  return tool_build({
    ...target,
    tool: "go",
    args: ["build", ...flags, "-o", "{out}", pkg],
    out: target.name,
    executable: true,
  });
}
function go_test({ pkg = "./...", flags = [], ...target }: NativeOptions & { pkg?: string }): void {
  command_test({ ...target, tool: "go", args: ["test", ...flags, pkg] });
}
function zig_binary({ entry, flags = [], ...target }: NativeOptions & { entry: string }) {
  return tool_build({
    ...target,
    tool: "zig",
    args: ["build-exe", entry, ...flags, "-femit-bin={out}"],
    out: target.name,
    executable: true,
  });
}
function zig_test({ entry, flags = [], ...target }: NativeOptions & { entry: string }): void {
  command_test({ ...target, tool: "zig", args: ["test", entry, ...flags] });
}
function dart_binary({ entry, flags = [], ...target }: NativeOptions & { entry: string }) {
  return tool_build({
    ...target,
    tool: "dart",
    args: ["compile", "exe", entry, ...flags, "-o", "{out}"],
    out: target.name,
    executable: true,
  });
}
function dart_test({ flags = [], ...target }: NativeOptions): void {
  command_test({ ...target, tool: "dart", args: ["test", ...flags] });
}
function java_binary({
  mainClass,
  flags = [],
  ...target
}: NativeOptions & { mainClass: string; srcs: readonly string[] }) {
  return tool_build({
    ...target,
    tool: "javac",
    args: ["-d", "{dir}", ...flags, ...target.srcs],
    out: mainClass.replaceAll(".", "/") + ".class",
    executable: true,
    launcher: ["java", "-cp", "{dir}", mainClass],
  });
}
interface DotnetOptions extends NativeOptions {
  project: string;
}
function dotnet_binary({
  project,
  assembly,
  flags = [],
  ...target
}: DotnetOptions & { assembly?: string }) {
  const dll =
    assembly ??
    project
      .split("/")
      .pop()
      ?.replace(/\.(cs|fs|vb)proj$/, "");
  if (!dll) throw Error("dotnet_binary needs an assembly name");
  return tool_build({
    ...target,
    tool: "dotnet",
    args: ["build", project, "-c", "{configuration}", "-o", "{dir}", ...flags],
    out: dll + ".dll",
    executable: true,
    launcher: ["dotnet", "{out}"],
  });
}
function dotnet_test({ project, flags = [], ...target }: DotnetOptions): void {
  command_test({
    ...target,
    tool: "dotnet",
    args: ["test", project, "-c", "{configuration}", ...flags],
  });
}

function proto_descriptor({ flags = [], ...target }: NativeOptions & { srcs: readonly string[] }) {
  return tool_build({
    ...target,
    tool: "protoc",
    args: ["--include_imports", "--descriptor_set_out={out}", ...flags, ...target.srcs],
    out: target.name + ".pb",
  });
}
