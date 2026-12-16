import { genRule, type Artifact, type Visibility } from "anvix/core";
import { xml } from "./xml.ts";

type AbsolutePath = `/${string}`;
export interface JobOptions {
  name: string;
  label: string;
  executable: AbsolutePath;
  args?: readonly string[];
  workingDirectory?: AbsolutePath;
  environment?: Readonly<Record<string, string>>;
  runAtLoad?: boolean;
  keepAlive?: boolean;
  standardOutPath?: AbsolutePath;
  standardErrorPath?: AbsolutePath;
  package?: boolean;
  visibility?: readonly Visibility[];
}

export type AgentOptions = JobOptions & { user?: never; group?: never };
export type DaemonOptions = JobOptions & { user?: string; group?: string };
export interface JobArtifact extends Artifact {
  readonly plist: `${string}.plist`;
  readonly directory: "LaunchAgents" | "LaunchDaemons";
}

function job(options: DaemonOptions, directory: JobArtifact["directory"]): JobArtifact {
  const { name, label, visibility } = options;
  if (!/^[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*$/.test(label) || label.length > 249)
    throw Error("invalid launchd label");
  if (directory === "LaunchAgents" && (options.user !== undefined || options.group !== undefined))
    throw Error("launchd agents run as the logged-in user");
  for (const value of [
    options.executable,
    options.workingDirectory,
    options.standardOutPath,
    options.standardErrorPath,
  ]) {
    if (value !== undefined && (!value.startsWith("/") || value.split("/").includes("..")))
      throw Error("expected an absolute launchd path");
  }
  const plist = `${label}.plist` as const;
  const lines = [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict>",
  ];
  function text(key: string, value: string) {
    lines.push("  <key>" + xml(key) + "</key>", "  <string>" + xml(value) + "</string>");
  }
  text("Label", label);
  lines.push("  <key>ProgramArguments</key>", "  <array>");
  for (const arg of [options.executable, ...(options.args ?? [])])
    lines.push("    <string>" + xml(arg) + "</string>");
  lines.push("  </array>");
  for (const [key, value] of [
    ["UserName", options.user],
    ["GroupName", options.group],
    ["WorkingDirectory", options.workingDirectory],
    ["StandardOutPath", options.standardOutPath],
    ["StandardErrorPath", options.standardErrorPath],
  ] as const)
    if (value !== undefined) {
      if (!value.trim()) throw Error("empty launchd " + key);
      text(key, value);
    }
  for (const [key, value] of [
    ["KeepAlive", options.keepAlive],
    ["RunAtLoad", options.runAtLoad],
  ] as const)
    if (value !== undefined)
      lines.push("  <key>" + key + "</key>", value ? "  <true/>" : "  <false/>");
  const env = options.environment;
  if (env) {
    lines.push("  <key>EnvironmentVariables</key>", "  <dict>");
    for (const key of Object.keys(env).sort()) {
      if (!key || key.includes("=")) throw Error("invalid launchd environment name");
      text(key, env[key]!);
    }
    lines.push("  </dict>");
  }
  lines.push("</dict>", "</plist>", "");
  const file = genRule({
    name,
    out: plist,
    tool: "anvix:write-file",
    args: [lines.join("\n")],
    ...(options.package && { package: true }),
    ...(visibility && { visibility }),
  });
  return { ...file, plist, directory };
}

export function agent(options: AgentOptions) {
  return job(options, "LaunchAgents");
}

export function daemon(options: DaemonOptions) {
  return job(options, "LaunchDaemons");
}
