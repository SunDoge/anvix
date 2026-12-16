import { toolBuild, commandTest, type Target, type Source } from "anvix/core";

export interface NativeOptions extends Target {
  flags?: readonly string[];
}
export function goBinary({ pkg = ".", flags = [], ...target }: NativeOptions & { pkg?: string }) {
  return toolBuild({
    ...target,
    tool: "go",
    args: ["build", ...flags, "-o", "{out}", pkg],
    out: target.name,
    executable: true,
  });
}
export function goTest({
  pkg = "./...",
  flags = [],
  ...target
}: NativeOptions & { pkg?: string }): void {
  commandTest({ ...target, tool: "go", args: ["test", ...flags, pkg] });
}
export function zigBinary({ entry, flags = [], ...target }: NativeOptions & { entry: string }) {
  return toolBuild({
    ...target,
    tool: "zig",
    args: ["build-exe", entry, ...flags, "-femit-bin={out}"],
    out: target.name,
    executable: true,
  });
}
export function zigTest({ entry, flags = [], ...target }: NativeOptions & { entry: string }): void {
  commandTest({ ...target, tool: "zig", args: ["test", entry, ...flags] });
}
export function dartBinary({ entry, flags = [], ...target }: NativeOptions & { entry: string }) {
  return toolBuild({
    ...target,
    tool: "dart",
    args: ["compile", "exe", entry, ...flags, "-o", "{out}"],
    out: target.name,
    executable: true,
  });
}
export function dartTest({ flags = [], ...target }: NativeOptions): void {
  commandTest({ ...target, tool: "dart", args: ["test", ...flags] });
}
export function javaBinary({
  mainClass,
  flags = [],
  ...target
}: NativeOptions & { mainClass: string; srcs: readonly Source[] }) {
  return toolBuild({
    ...target,
    tool: "javac",
    args: ["-d", "{dir}", ...flags, "{srcs}"],
    out: mainClass.replaceAll(".", "/") + ".class",
    executable: true,
    launcher: ["java", "-cp", "{dir}", mainClass],
  });
}
export interface DotnetOptions extends NativeOptions {
  project: string;
}
export function dotnetBinary({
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
  if (!dll) throw Error("dotnetBinary needs an assembly name");
  return toolBuild({
    ...target,
    tool: "dotnet",
    args: ["build", project, "-c", "{configuration}", "-o", "{dir}", ...flags],
    out: dll + ".dll",
    executable: true,
    launcher: ["dotnet", "{out}"],
  });
}
export function dotnetTest({ project, flags = [], ...target }: DotnetOptions): void {
  commandTest({
    ...target,
    tool: "dotnet",
    args: ["test", project, "-c", "{configuration}", ...flags],
  });
}

export function protoDescriptor({
  flags = [],
  ...target
}: NativeOptions & { srcs: readonly Source[] }) {
  return toolBuild({
    ...target,
    tool: "protoc",
    args: ["--include_imports", "--descriptor_set_out={out}", ...flags, "{srcs}"],
    out: target.name + ".pb",
  });
}
